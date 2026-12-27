//! `user_home` and `project_root_beside`: a user's home under the project, and the project root a
//! booted process derives every non-strategy path from.

use super::*;

/// A single-person install's home is `<project>/users/local`, and every folder of the table hangs
/// off it under the name it has today.
#[test]
fn the_local_home_is_under_users_and_holds_the_table() {
    let project = Path::new("/srv/vike");
    let home = user_home(project, LOCAL_USER_ID).expect("`local` is a plain name");
    assert_eq!(home, project.join(PROJECT_USERS_DIR).join("local"));
    assert_eq!(home, Path::new("/srv/vike/users/local"));
    assert!(USER_HOME_DIRS.contains(&PROJECT_STRATEGIES_DIR));
    let mut names = USER_HOME_DIRS.to_vec();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), USER_HOME_DIRS.len(), "one folder, one name");
}

/// An id that is not a plain name is refused, never rewritten: it would be a path component.
#[test]
fn an_id_that_could_lead_out_of_users_is_refused() {
    let project = Path::new("/srv/vike");
    let (too_long, longest) = ("x".repeat(65), "x".repeat(64));
    for bad in ["", "..", ".", "a/b", "a\\b", "C:", "a b", "é", too_long.as_str()] {
        assert_eq!(user_home(project, bad), None, "{bad:?} must be refused");
    }
    for good in ["local", "user_01HXYZ", "a-b", longest.as_str()] {
        assert!(user_home(project, good).is_some(), "{good:?} is a plain name");
    }
}

/// The trap the root resolver exists for: once the strategies folder sits in a user's home, its
/// parent is that home, while the project root is still the settings folder's parent.
#[test]
fn the_root_is_the_settings_parent_not_the_moved_strategies_parent() {
    let project = Path::new("/srv/vike");
    let settings = project.join(PROJECT_SETTINGS_DIR);
    let moved = user_home(project, LOCAL_USER_ID).unwrap().join(PROJECT_STRATEGIES_DIR);
    assert_eq!(project_root_beside(Some(&settings)).as_deref(), Some(project));
    assert_ne!(moved.parent(), Some(project), "the moved folder's parent is the user's home");
    assert_eq!(
        strategies_dir_beside(Some(&settings)),
        Some(moved),
        "the user's own strategies are in the local home, never `<project>/strategies`"
    );
}

/// The home beside a settings directory is the local one; `VIKE_USER_DATA_DIR` names it outright, a
/// blank value is ignored, and no settings directory means no home.
#[test]
fn the_home_beside_the_settings_is_the_local_one_unless_overridden() {
    let settings = Path::new("/srv/vike").join(PROJECT_SETTINGS_DIR);
    assert_eq!(
        user_home_beside(None, Some(&settings)).as_deref(),
        Some(Path::new("/srv/vike/users/local"))
    );
    assert_eq!(
        user_home_beside(Some("  "), Some(&settings)),
        user_home_beside(None, Some(&settings))
    );
    assert_eq!(user_home_beside(Some("/mnt/mine"), None).as_deref(), Some(Path::new("/mnt/mine")));
    assert_eq!(user_home_beside(None, None), None);
}

/// The library is the release's tree under `vendor/` on an install, and the tracked `strategies/` in a
/// source checkout (a root declaring a `[workspace]`), never the user's folder.
#[test]
fn the_library_is_vendor_on_an_install_and_the_tracked_folder_in_a_checkout() {
    let install = Scratch::new("library-install");
    assert_eq!(
        library_strategies_dir(install.path()),
        install.path().join("vendor").join("vike-strategies")
    );
    let checkout = Scratch::new("library-checkout");
    std::fs::write(checkout.path().join(CARGO_MANIFEST), "[workspace]\n").unwrap();
    assert_eq!(
        library_strategies_dir(checkout.path()),
        checkout.path().join(PROJECT_STRATEGIES_DIR)
    );
}

/// A folder still at its old place, with nothing at its new one, is named with where it goes; once
/// moved (or never there) it is not. A checkout's tracked `strategies/` is the library, never named.
#[test]
fn a_folder_left_before_the_move_is_named_with_its_new_place() {
    let project = Scratch::new("before-move");
    let home = user_home(project.path(), LOCAL_USER_ID).unwrap();
    assert!(folders_before_the_move(project.path()).is_empty(), "a fresh install");
    std::fs::create_dir_all(project.path().join(PROJECT_STRATEGIES_DIR)).unwrap();
    std::fs::create_dir_all(project.path().join(PROJECT_USER_DATA_DIR).join(RUNS_SUBDIR)).unwrap();
    std::fs::create_dir_all(home.join(RUNS_SUBDIR)).unwrap();
    assert_eq!(
        folders_before_the_move(project.path()),
        vec![(project.path().join(PROJECT_STRATEGIES_DIR), home.join(PROJECT_STRATEGIES_DIR))],
        "runs is moved already; strategies is not"
    );
    std::fs::write(project.path().join(CARGO_MANIFEST), "[workspace]\n").unwrap();
    assert!(
        folders_before_the_move(project.path()).is_empty(),
        "a checkout's strategies/ is the library"
    );
}

/// No settings directory, or a bare relative one, has no project above it.
#[test]
fn no_settings_or_a_rootless_one_has_no_root() {
    assert_eq!(project_root_beside(None), None);
    assert_eq!(project_root_beside(Some(Path::new(PROJECT_SETTINGS_DIR))), None);
}
