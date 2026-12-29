use super::*;

/// **The one address ladder, for both hubs**: the flag, then the setting, then the hub's compiled-in default.
/// A BLANK rung is an ABSENT one (a row or a flag set to `""` must not dial the empty string), and a padded
/// one is trimmed. Every door dials through these two, so none can aim a box at another hub than its
/// neighbour does.
#[test]
fn the_dial_address_is_the_flag_then_the_setting_then_the_default_and_a_blank_rung_is_absent() {
    for (dial, default) in [
        (
            datahub_dial_address as fn(Option<&str>, Option<&str>) -> String,
            vike_config::DEFAULT_DATAHUB_ADDRESS,
        ),
        (backtesthub_dial_address, vike_config::DEFAULT_BACKTEST_ADDRESS),
    ] {
        assert_eq!(dial(Some("<host>:1"), Some("<host>:2")), "<host>:1");
        assert_eq!(dial(None, Some("<host>:2")), "<host>:2");
        assert_eq!(dial(None, None), default);
        assert_eq!(dial(Some("   "), Some("<host>:2")), "<host>:2");
        assert_eq!(dial(Some(""), None), default);
        assert_eq!(dial(None, Some(" ")), default, "a blank SETTING is skipped too");
        assert_eq!(dial(Some(" <host>:1 "), None), "<host>:1");
    }
}

/// **The tradehub's ladder (variant A)**: the flag, then `config.node_addr`, blank rungs skipped and values trimmed as
/// above; with neither, the one refusal naming `vike-trader backend connect`, never a guessed port.
#[test]
fn the_node_is_the_flag_then_the_setting_and_neither_is_refused_naming_backend_connect() {
    use crate::refusals::{RefusalClientNodeAddress, RefusalClientNodeAddressId};
    assert_eq!(node_dial_address(Some("<host>:1"), Some("<host>:2")).unwrap(), "<host>:1");
    assert_eq!(node_dial_address(None, Some(" <host>:2 ")).unwrap(), "<host>:2");
    assert_eq!(node_dial_address(Some(" "), Some("<host>:2")).unwrap(), "<host>:2");
    for (flag, row) in [(None, None), (Some(""), Some("  "))] {
        let refusal = node_dial_address(flag, row).unwrap_err();
        assert_eq!(refusal, RefusalClientNodeAddress::Unset);
        assert_eq!(refusal.id(), RefusalClientNodeAddressId::Unset);
    }
    assert!(RefusalClientNodeAddress::Unset.rendered().starts_with("error [dial.node.unset]: "));
    assert!(RefusalClientNodeAddress::Unset.to_string().contains("`vike-trader backend connect`"));
}

/// A loader warning is SURFACED, never swallowed. [`Resolved::from_booted`] emits exactly what
/// [`settings_warning_lines`] returns, so proving a warning survives that step proves the
/// dispatcher prints it — the failure this guards is the loader resolving something the
/// operator did not write while they believe their own file is in force. (Warnings were
/// swallowed here until Phase 6c.)
///
/// ⚠ The warning is HAND-STUFFED, which it deliberately was not before. This drove
/// `Settings::clamp_to_policy` — `policy.rate.max_utilization` over
/// `preferences.rate_utilization` — and that clamp was removed with both of its fields: a
/// ceiling that bounded a value nothing read. The loader HAS a producer again
/// (`vike_config::NO_SETTINGS_DIRECTORY_WARNING`), and this test deliberately does not use it:
/// driving the real one would test the producer, where what this gates is the half that lives in
/// THIS crate and was the actual Phase-6c defect — a warning that exists reaches the operator,
/// verbatim.
#[test]
fn a_loader_warning_is_surfaced_not_swallowed() {
    let mut settings = vike_config::Settings::default();
    settings.warnings.push("preferences.something was resolved to 0.5".to_string());

    let lines = settings_warning_lines("a-program", &settings);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("a-program: settings: "), "the program's name: {}", lines[0]);
    assert!(lines[0].contains("preferences.something"), "names the key: {}", lines[0]);
    assert!(lines[0].contains("0.5"), "carried verbatim, not summarised: {}", lines[0]);
}

/// The quiet path stays quiet: nothing to resolve ⇒ nothing printed, so a line on stderr always
/// means something actually happened. Load-bearing for `vike-mcp`, whose stdout is a
/// protocol and whose stderr an agent may still read.
///
/// ⚠ The second half used to drive `load(None, …)` and assert silence, and that is no longer a
/// clean load — it is the "no project resolved" case, which now says so
/// (`vike_config::NO_SETTINGS_DIRECTORY_WARNING`). Both halves are kept and the second is
/// INVERTED rather than deleted: a `vike-trader` run from outside any project must still print
/// exactly one line, on stderr, and never on the stdout `mcp` speaks a protocol over.
#[test]
fn a_clean_load_prints_nothing_and_a_projectless_one_prints_exactly_one_line() {
    assert!(settings_warning_lines("a-program", &vike_config::Settings::default()).is_empty());
    let settings = vike_config::load(None).unwrap();
    let lines = settings_warning_lines("a-program", &settings);
    assert_eq!(lines.len(), 1, "no project ⇒ exactly one line: {lines:?}");
    assert!(lines[0].contains("no settings directory resolved"), "{}", lines[0]);
}

/// The one device-key read: no row is no key, a row is its key with the `person/device` it was registered as, and a
/// row whose document is no key is a fault carrying the row's key id (and no byte of it).
#[test]
fn a_device_key_row_reads_as_its_key_and_name_or_as_a_named_fault() {
    let (key, document) = vike_hub_protocol::access::DeviceKey::generate().expect("a key");
    let row = |private_key: Vec<u8>| vike_secrets::access::DeviceKeyRow {
        key_id: key.key_id(),
        person: "owner".to_string(),
        device: "pc".to_string(),
        private_key,
        created_ms: 0,
    };
    assert!(matches!(device_key_of(Ok(None)), Ok(None)));
    let Ok(Some((held, name))) = device_key_of(Ok(Some(row(document)))) else {
        panic!("a usable row");
    };
    assert_eq!((held.key_id(), name.as_str()), (key.key_id(), "owner/pc"));
    match device_key_of(Ok(Some(row(b"not a key".to_vec())))) {
        Err(DeviceKeyFault::NotAKey { key_id, .. }) => assert_eq!(key_id, key.key_id()),
        other => panic!("not a key reads {other:?}"),
    }
}

/// A [`Resolved`] over `settings_dir`, its store opened there, with the boot's device-key read `booted_device_key`.
fn resolved_over(
    settings_dir: &Path,
    booted_device_key: Option<Result<Option<vike_secrets::access::DeviceKeyRow>, String>>,
) -> Resolved {
    let location = vike_secrets::StoreLocation::new(settings_dir);
    Resolved {
        policy_max_notional: None,
        policy_max_mount_leverage: None,
        seal_refusal: None,
        settings_dir: Some(settings_dir.to_path_buf()),
        state_dir: None,
        settings_dir_override: None,
        user_data_dir: None,
        user_home: None,
        project_root: None,
        node_addr: None,
        node_ack_wait: std::time::Duration::ZERO,
        backtest_addr: None,
        datahub_addr: None,
        hub_proxy: None,
        link_patience: vike_tradehub_client::liveness::LinkPatience::default(),
        journal_dir: None,
        log_file_level: String::new(),
        env: HashMap::new(),
        store: vike_secrets::CredentialStore::open(
            Some(location),
            vike_secrets::CredentialScope::Full,
        ),
        booted_device_key,
    }
}

/// **The store probe opens no database once the boot read the device key** (the accesshub door's false "cannot read
/// the settings database" at every start, its fence refusing `keys.db`): it says the store's permission finding
/// alone, off a `stat`; a process whose boot read no key opens the store and says a fault loudly.
#[test]
fn the_store_probe_after_a_boot_key_read_says_the_permission_finding_and_opens_nothing() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let db = vike_secrets::legacy_db_path_in(dir.path());
    std::fs::create_dir_all(db.parent().expect("a db dir")).expect("the db dir");
    // A store that exists and will not open, as a fenced process meets it.
    std::fs::write(&db, b"not a database").expect("the store");

    let unfenced = store_warning(&resolved_over(dir.path(), None), "p").expect("a fault is said");
    assert!(unfenced.starts_with("p: cannot read the settings database: "), "{unfenced}");

    let booted = resolved_over(dir.path(), Some(Ok(None)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        let line = store_warning(&booted, "p").expect("a too-open store is said");
        assert!(line.starts_with("p: ⚠ ") && line.contains("chmod 600"), "{line}");
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
    assert_eq!(store_warning(&booted, "p"), None, "the unopenable store is not opened");
}

/// The refusal reads as the command the operator typed, and carries the mark's reason whole.
#[test]
fn the_seal_refusal_names_the_command_it_refuses() {
    let text = seal_refusal_text("a-program a-verb", "the seal is broken");
    assert!(text.starts_with("REFUSED: `a-program a-verb` will not run"), "{text}");
    assert!(text.contains("the seal is broken"), "{text}");
    assert!(text.ends_with(vike_config::UNSOUND_STORE_REPAIR), "{text}");
}

/// A scripted node answering `StrategyStatus`, the one a real tradehub client reaches below.
fn status_node() -> std::net::SocketAddr {
    use vike_tradehub_client::proto::FEATURE_STRATEGY_VERBS;
    use vike_tradehub_client::test_support::strategy_node::{old_node_features, scripted_node};
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into());
    scripted_node(features).0
}

/// **An empty `config.hub_proxy` is the direct dial** (decision 0342): [`hub_dial`] names no proxy, walks the very
/// addresses the plain address walks, and a real tradehub client reaches its node on it as before the row.
#[test]
fn a_dial_with_no_hub_proxy_is_the_direct_dial() {
    use vike_hub_protocol::frame::{HubAddress, HubDial};
    use vike_tradehub_client::test_support::strategy_node::{KEY, canned_status};
    let node = status_node();
    let address = node.to_string();
    let dial = hub_dial(&address, None);
    assert_eq!(dial, HubDial { proxy: None, target: address.clone() });
    assert!(dial.hub_proxy().is_none(), "no proxy is named");
    assert_eq!(
        dial.hub_addrs().expect("resolves"),
        address.as_str().hub_addrs().expect("resolves")
    );
    let status =
        vike_tradehub_client::strategy_status(&dial, KEY).expect("the node answers directly");
    assert_eq!(status, canned_status());
}

/// **A set `config.hub_proxy` carries a real client to its hub THROUGH the tunnel's one SOCKS5 port**: the tradehub
/// client's `StrategyStatus` goes to a SOCKS5 stub, which reads the hub by its NAME (as the far end would resolve it),
/// then relays to the scripted node, and the node's canned status comes back whole.
#[test]
fn a_set_hub_proxy_carries_the_tradehub_client_through_socks5_to_its_hub() {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use vike_tradehub_client::test_support::strategy_node::{KEY, canned_status};

    let node = status_node();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let proxy = listener.local_addr().expect("local addr");
    let stub = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().expect("accept the client");
        let mut greeting = [0u8; 3];
        client.read_exact(&mut greeting).expect("the greeting");
        assert_eq!(greeting, [0x05, 0x01, 0x00], "version 5, one method, no authentication");
        client.write_all(&[0x05, 0x00]).expect("choose no authentication");
        // The hub as the far end names it; its port is no hub's (`hub_port_dial_gate`), and only this stub reads it.
        let mut want = vec![0x05, 0x01, 0x00, 0x03, 9];
        want.extend_from_slice(b"localhost");
        want.extend_from_slice(&17879u16.to_be_bytes());
        let mut connect = vec![0u8; want.len()];
        client.read_exact(&mut connect).expect("the CONNECT");
        assert_eq!(connect, want, "the hub goes out by its name");
        let mut upstream = TcpStream::connect(node).expect("the far end reaches the node");
        client.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).expect("the reply");
        let (mut client_in, mut upstream_out) = (
            client.try_clone().expect("clone the client side"),
            upstream.try_clone().expect("clone the node side"),
        );
        let up = std::thread::spawn(move || {
            let _ = std::io::copy(&mut client_in, &mut upstream_out);
            let _ = upstream_out.shutdown(Shutdown::Write);
        });
        let _ = std::io::copy(&mut upstream, &mut client);
        let _ = client.shutdown(Shutdown::Write);
        up.join().expect("the relay toward the node ends");
    });

    let dial = hub_dial("localhost:17879", Some(proxy));
    let status = vike_tradehub_client::strategy_status(&dial, KEY)
        .expect("the node answers through the proxy");
    assert_eq!(status, canned_status());
    stub.join().expect("the stub saw the CONNECT it expects");
}
