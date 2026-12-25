//! The removed per-project file, `<project>/vike.toml`: refused by full path, and a probe that
//! could not answer says so instead of claiming the file is there.

use super::*;
use std::assert_matches;

// -- the removed FILE -----------------------------------------------------------------------

/// `<project>/settings` -> the project is its parent, and that is the only place looked at.
#[test]
fn a_project_file_beside_the_settings_directory_is_refused_by_full_path() {
    let project = tempfile::tempdir().unwrap();
    let settings = project.path().join("settings");
    std::fs::create_dir(&settings).unwrap();
    let file = project.path().join(REMOVED_PROJECT_FILE);
    std::fs::write(&file, "[config]\nlog_dir = \"/from/project\"\n").unwrap();

    let err = refuse_removed_project_file(Some(&settings)).unwrap_err();
    assert_matches!(err, ConfigError::RemovedProjectFile { .. }, "{err}");
    let msg = err.to_string();
    assert!(msg.contains(&file.display().to_string()), "names the exact file: {msg}");
    assert!(msg.contains("NO LONGER READ"), "{msg}");
    // Both sections, so the operator never has to guess which one a key goes under — and
    // neither is named as a FILE to write into, since there is none any more (the message still
    // names the removed `vike.toml` itself, by its full path, which is the file being refused).
    assert!(msg.contains("config set config."), "{msg}");
    assert!(msg.contains("config set preferences."), "{msg}");
    // The seen-file sentence, whose whole text
    // `a_file_that_was_actually_seen_still_gets_the_delete_it_message` pins: no settings file is
    // named as a write target.
    assert_eq!(msg, removed_project_file_message(&file, &RemovedFileProbe::Present));

    // ⚠ THE rule: refuse and instruct, never act on somebody else's file.
    assert!(file.is_file(), "the refusal must not delete, move or rewrite the operator's file");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[config]\nlog_dir = \"/from/project\"\n",
        "nor edit it"
    );
}

/// Absent is the normal case, and it must cost nothing and say nothing.
#[test]
fn no_project_file_starts_normally() {
    let project = tempfile::tempdir().unwrap();
    let settings = project.path().join("settings");
    std::fs::create_dir(&settings).unwrap();
    assert!(refuse_removed_project_file(Some(&settings)).is_ok());
    // No settings directory at all ⇒ no project ⇒ nothing that could be misleading anybody.
    assert!(refuse_removed_project_file(None).is_ok());
}

/// A directory named `vike.toml` still refuses: `metadata` succeeds, and the operator who made
/// one is at least as confused as the one who wrote a file. Only `NotFound` is absence.
#[test]
fn only_not_found_counts_as_absent() {
    let project = tempfile::tempdir().unwrap();
    let settings = project.path().join("settings");
    std::fs::create_dir(&settings).unwrap();
    std::fs::create_dir(project.path().join(REMOVED_PROJECT_FILE)).unwrap();
    let err = refuse_removed_project_file(Some(&settings)).unwrap_err();
    // `metadata` SUCCEEDED, so this really is the "it is there, delete it" answer.
    assert_matches!(
        err,
        ConfigError::RemovedProjectFile { probe: RemovedFileProbe::Present, .. },
        "{err}"
    );
}

// -- the probe that could not answer -----------------------------------------------------
//
// ⚠ The refusal below is the SAME refusal. Nothing here relaxes it: absence must be
// established, and it was not. What is under test is the CLAIM the message makes.

/// **A stat that failed must not be reported as a file that exists.**
///
/// This is the the CI box defect: under `ProtectHome=yes` the stat of a project root inside `$HOME`
/// returns `EACCES`, and the old single message told the operator a `vike.toml` was present and
/// to delete it — a file that was not there, with none of the causes that produce that errno
/// named. Asserted on the message function directly, with a synthesized error, so the claim is
/// pinned without needing a filesystem that can produce one (the wired end-to-end proof is
/// `a_path_that_cannot_be_probed_refuses_without_claiming_the_file_exists` below).
#[test]
fn an_unprobeable_path_says_so_instead_of_asserting_the_file_is_present() {
    let file = Path::new("/home/the operator/vike-trader-rust").join(REMOVED_PROJECT_FILE);
    let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let errno = e.to_string();
    let msg = removed_project_file_message(&file, &RemovedFileProbe::Unestablished(e));

    // ⚠ THE assertion: it never claims the file is there, and never orders a deletion of it.
    assert_eq!(
        msg,
        format!(
            "{path} could not be STATTED: {errno} — this is NOT the same as absent, and it is NOT \
             evidence that the file is there. The per-project override layer is NO LONGER READ, \
             and a path whose absence cannot be ESTABLISHED refuses rather than being assumed \
             empty: a file nobody can see is precisely the one an operator would believe is in \
             force.\n⚠ It may not exist at all. Under a systemd unit the likeliest cause is the \
             sandbox rather than a leftover file: ProtectHome=yes makes /home, /root and \
             /run/user unreachable, so a stat below them fails with `Permission denied` whether \
             or not anything is there, and ProtectSystem=strict does the same outside what \
             ReadWritePaths= / ReadOnlyPaths= name. Give the unit access to the project \
             directory {project}, relax ProtectHome= to read-only, or name a project the \
             process can see with VIKE_SETTINGS_DIR. Otherwise it is ordinary permissions: a \
             parent directory this process cannot search (no `x` bit) fails identically.\nIf \
             {path} really is there, it is the removed layer: write its \
             `[config]`/`[preferences]` keys with `vike-trader config set config.<key> <value>` / \
             `vike-trader config set preferences.<key> <value>`, then delete it.\nNothing has been \
             moved or deleted for you.",
            path = file.display(),
            project = file.parent().unwrap().display(),
        ),
        "the message asserts something it does not know"
    );
    assert!(msg.contains("could not be STATTED"), "{msg}");
    assert!(msg.contains("NOT the same as absent"), "{msg}");
    assert!(msg.contains("may not exist at all"), "the operator must be told this: {msg}");
    // The errno itself, verbatim — the first clue, and the thing to search for.
    assert!(msg.contains(&errno), "the os error `{errno}` must be quoted: {msg}");
    // …and the causes that actually produce it, in the vocabulary `unwritable_store_root` uses.
    assert!(msg.contains("ProtectHome="), "the measured cause must be named: {msg}");
    assert!(msg.contains("ProtectSystem=strict"), "the sibling cause must be named: {msg}");
    assert!(msg.contains("VIKE_SETTINGS_DIR"), "the way out must be named: {msg}");
    // Still the full path, and still the promise that nothing was touched.
    assert!(msg.contains(&file.display().to_string()), "{msg}");
    assert!(msg.contains("Nothing has been moved or deleted"), "{msg}");
}

/// …and the answer that DID see something is untouched: it still says present, still names both
/// destinations, still orders the deletion. A fix that blurred the two messages into one
/// hedge would have replaced a false claim with no claim.
#[test]
fn a_file_that_was_actually_seen_still_gets_the_delete_it_message() {
    let file = Path::new("/srv/vike-<unit>").join(REMOVED_PROJECT_FILE);
    let msg = removed_project_file_message(&file, &RemovedFileProbe::Present);
    assert!(msg.contains("is present"), "{msg}");
    assert!(msg.contains("NO LONGER READ"), "{msg}");
    assert!(msg.contains(&format!("then delete {}", file.display())), "{msg}");
    assert_eq!(
        msg,
        format!(
            "{path} is present, but the per-project override layer is NO LONGER READ — removed \
             because a fifth settings file above <project>/settings/ reintroduces the `which \
             file won?` question that directory exists to answer. There are no settings files to \
             move its keys into any more either (`docs/decisions/0086`): write each \
             `[config]`/`[preferences]` key it holds with `vike-trader config set config.<key> \
             <value>` / `vike-trader config set preferences.<key> <value>`, then delete {path}.\n\
             [policy] and [flags] tables were never accepted in it; write those with `vike-trader \
             config set policy.<key> <value>` / `vike-trader config set flags.<key> <value>`.\n\
             Nothing has been moved or deleted for you: it is your file.",
            path = file.display(),
        ),
        "the two answers must not blur"
    );
}

/// **The wired proof, through the real `std::fs::metadata`.**
///
/// A regular FILE standing where `<project>` should be: every probe below it fails with
/// `ENOTDIR`, which is **uid-independent** — the trick `vike-secrets`' own store tests use,
/// because `chmod 000` proves nothing when the suite runs as root, which CI does.
///
/// ⚠ What it does and does not stand in for. It is a genuine non-`NotFound` stat failure
/// reaching the real function, so it proves the arm is WIRED and that the message never claims
/// presence. It is not `EACCES`, so it does not reproduce `ProtectHome=` itself — that is
/// `a_genuine_eacces_is_reported_the_same_way`'s job when the process is not root, and the
/// the CI box measurement's otherwise. Unix-only: on Windows a path through a regular file resolves
/// to `ERROR_PATH_NOT_FOUND`, which maps to `NotFound` — i.e. Windows answers "absent" and the
/// fixture cannot be built there at all.
#[cfg(unix)]
#[test]
fn a_path_that_cannot_be_probed_refuses_without_claiming_the_file_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::write(&project, "a regular file, not a directory").unwrap();
    let settings = project.join("settings");

    let err = refuse_removed_project_file(Some(&settings)).unwrap_err();
    assert_matches!(
        err,
        ConfigError::RemovedProjectFile { probe: RemovedFileProbe::Unestablished(_), .. },
        "a failed stat is not established absence, and not established presence either: {err}"
    );
    let msg = err.to_string();
    // The unprobed answer's lead, never the seen one's ("{path} is present"); its whole text is
    // `an_unprobeable_path_says_so_instead_of_asserting_the_file_is_present`'s.
    let lead = format!("{} could not be STATTED: ", project.join(REMOVED_PROJECT_FILE).display());
    assert!(msg.starts_with(&lead), "{msg}");
    assert!(msg.contains("could not be STATTED"), "{msg}");
    assert!(msg.contains(&project.join(REMOVED_PROJECT_FILE).display().to_string()), "{msg}");
    // The errno survives as a `source`, so a caller can match on the kind, not the prose.
    let source = std::error::Error::source(&err).expect("the io error must be carried");
    assert!(!source.to_string().is_empty(), "{source}");
}

/// The real thing when the environment allows it: a project directory the process genuinely
/// cannot search, which is `EACCES` — the exact errno `ProtectHome=yes` produces.
///
/// Self-skips as root (and on any filesystem ignoring the mode), where `0o000` denies nothing;
/// the ENOTDIR fixture above is what always runs. Same shape as `vike-data`'s
/// `open_under_an_unwritable_parent_reports_the_sandbox_diagnosis`.
#[cfg(unix)]
#[test]
fn a_genuine_eacces_is_reported_the_same_way() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    let settings = project.join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    // No `x` bit: nothing inside can be resolved, exactly as under `ProtectHome=yes`.
    std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o000)).unwrap();

    let outcome = refuse_removed_project_file(Some(&settings));

    // Restore first, so a failing assertion cannot leave an unremovable directory behind.
    let _ = std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o755));

    match outcome {
        Err(ConfigError::RemovedProjectFile {
            probe: RemovedFileProbe::Unestablished(e), ..
        }) => {
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
        }
        // Root, or a filesystem ignoring the mode: the fixture proved nothing, so say so.
        other => {
            eprintln!("skipped: this process can stat through a 0o000 directory (got {other:?})")
        }
    }
}

/// A settings directory with no parent has no project, so there is nothing to probe. The
/// loader's behaviour there is "skip the check", not "guess a directory".
#[test]
fn a_parentless_settings_directory_is_skipped_rather_than_guessed_at() {
    let root = if cfg!(windows) { Path::new("C:\\") } else { Path::new("/") };
    assert!(refuse_removed_project_file(Some(root)).is_ok());
}
