use super::*;

/// A box with an (empty) settings store.
fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    crate::plant_settings_rows(dir.path(), &crate::StoredSettings::default()).expect("plant");
    dir
}

/// The first record is kept; the same key asked again answers it and writes nothing; another file of the mount is
/// another key.
#[test]
fn a_mount_sdk_is_recorded_once_and_never_moved() {
    let dir = store();
    assert_eq!(recorded_mount_sdk(dir.path(), "m", "a.rs").expect("read"), None);
    assert_eq!(record_mount_sdk(dir.path(), "m", "a.rs", 7).expect("record"), 7);
    assert_eq!(record_mount_sdk(dir.path(), "m", "a.rs", 9).expect("asked again"), 7);
    assert_eq!(recorded_mount_sdk(dir.path(), "m", "a.rs").expect("read"), Some(7));
    assert_eq!(record_mount_sdk(dir.path(), "m", "b.rs", 9).expect("another file"), 9);
    assert_eq!(
        read_mount_sdks(dir.path()).expect("read"),
        vec![
            MountSdkRow { mount_id: "m".into(), strategy_file: "a.rs".into(), sdk: 7 },
            MountSdkRow { mount_id: "m".into(), strategy_file: "b.rs".into(), sdk: 9 },
        ]
    );
}

/// No store: nothing is read and nothing is created.
#[test]
fn no_store_records_nothing_and_creates_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(read_mount_sdks(dir.path()).expect("read").is_empty());
    let refused = record_mount_sdk(dir.path(), "m", "a.rs", 7).expect_err("no store");
    assert!(matches!(refused.kind, StoreErrorKind::NoSettingsDatabase), "{refused}");
    assert!(!db_path_in(dir.path()).exists(), "no store is created");
}
