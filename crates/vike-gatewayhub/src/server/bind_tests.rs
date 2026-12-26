use super::*;

#[test]
fn loopback_binds() {
    let listener = bind_loopback("127.0.0.1:0").expect("loopback binds");
    assert!(listener.local_addr().expect("addr").ip().is_loopback());
    assert!(check_listener(&listener).is_ok());
}

#[test]
fn every_non_loopback_spelling_is_refused() {
    for addr in ["0.0.0.0:0", "[::]:0", "192.0.2.7:7883", "<host>:7883"] {
        match bind_loopback(addr) {
            Err(BindRefusal::NotLoopback(a)) => assert!(!a.ip().is_loopback(), "{addr}"),
            other => panic!("`{addr}` was not refused as non-loopback: {other:?}"),
        }
    }
}

#[test]
fn the_refusal_names_the_address_and_offers_no_flag() {
    let text = bind_loopback("0.0.0.0:7883").expect_err("refused").to_string();
    assert!(text.contains("0.0.0.0:7883"), "{text}");
    assert!(text.contains("LOOPBACK ONLY"), "{text}");
    assert!(text.contains("no flag"), "{text}");
    assert!(text.contains("SSH tunnel"), "{text}");
}

#[test]
fn an_unparseable_address_is_refused_not_bound() {
    assert!(matches!(bind_loopback("not-an-address"), Err(BindRefusal::Unresolvable(_))));
    assert!(matches!(check_loopback(&[]), Err(BindRefusal::Unresolvable(_))));
}

#[test]
fn a_name_resolving_to_a_loopback_and_a_lan_address_is_exposed() {
    let mixed: Vec<SocketAddr> =
        vec!["127.0.0.1:1".parse().unwrap(), "192.0.2.9:1".parse().unwrap()];
    assert!(
        matches!(check_loopback(&mixed), Err(BindRefusal::NotLoopback(a)) if a.ip().to_string() == "192.0.2.9")
    );
}

#[test]
fn a_listener_bound_elsewhere_is_checked_again() {
    let public = TcpListener::bind("0.0.0.0:0").expect("wildcard binds in a test");
    assert!(matches!(check_listener(&public), Err(BindRefusal::NotLoopback(_))));
}

#[test]
fn the_refusal_converts_to_an_io_error_a_root_can_return() {
    let e: io::Error = bind_loopback("0.0.0.0:0").expect_err("refused").into();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
}

/// The second arm: owner-only, made in a missing state directory, a symlink at the path refused, and the drop removes
/// the file only while it is still this listener's (a newer one that replaced it keeps its own).
#[cfg(unix)]
#[test]
fn the_unix_arm_is_owner_only_and_removes_only_its_own_file() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("dir");
    let dir = root.path().join("state");
    let first = bind_unix(&dir).expect("binds, making the directory");
    let path = first.path().to_path_buf();
    assert_eq!(path, dir.join(vike_gatewayhub_client::client::GATEWAYHUB_SOCKET_FILE));
    let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // A second bind while the first listens: refused, the file untouched.
    let again = bind_unix(&dir).expect_err("someone listens");
    assert_eq!(again.kind(), io::ErrorKind::AddrInUse, "{again}");
    // Replaced behind the first's back (its listener gone quiet): the first's drop leaves the newer file.
    std::fs::remove_file(&path).expect("remove");
    let newer = bind_unix(&dir).expect("binds again");
    drop(first);
    assert!(path.exists(), "the newer listener's socket survives the older one's drop");
    drop(newer);
    assert!(!path.exists(), "its own drop removes it");
    // A symlink at the path is refused and left.
    std::os::unix::fs::symlink(root.path().join("elsewhere"), &path).expect("symlink");
    assert!(bind_unix(&dir).is_err());
    assert!(std::fs::symlink_metadata(&path).expect("kept").file_type().is_symlink());
}
