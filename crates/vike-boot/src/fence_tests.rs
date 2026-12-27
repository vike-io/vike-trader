//! The fence table's own tests: what each daemon's arm may reach, and what none may, in both positions of the mirror
//! switch. The kernel half (a fenced process really refused) is `tests/daemon_fence.rs`.

use super::*;

const ALL: [FenceDaemon; 7] = [
    FenceDaemon::Tradehub,
    FenceDaemon::Gatewayhub,
    FenceDaemon::Datahub,
    FenceDaemon::Backtesthub,
    FenceDaemon::Telegram,
    FenceDaemon::Mcp { trace: true },
    FenceDaemon::Accesshub,
];

/// The research daemons: they write no settings row and serve, or are, the side a stranger reaches.
const RESEARCH: [FenceDaemon; 4] = [
    FenceDaemon::Backtesthub,
    FenceDaemon::Telegram,
    FenceDaemon::Mcp { trace: true },
    FenceDaemon::Accesshub,
];

fn table(daemon: FenceDaemon, mirror: bool) -> DaemonFence {
    rules(
        daemon,
        Some(Path::new("/srv/p/settings")),
        &Settings::default(),
        &FenceExtras::default(),
        mirror,
    )
}

#[test]
fn the_key_folder_is_the_gatewayhubs_alone_once_the_mirror_stops() {
    let keys = Path::new("/srv/p/settings/db/keys.db");
    for daemon in ALL {
        let fence = table(daemon, false);
        assert_eq!(
            fence.covers(keys),
            daemon == FenceDaemon::Gatewayhub,
            "{daemon:?} and keys.db, mirror off"
        );
    }
}

#[test]
fn while_the_mirror_runs_only_the_stores_writers_reach_the_key_folder() {
    let keys = Path::new("/srv/p/settings/db/keys.db");
    for daemon in ALL {
        let writer = matches!(
            daemon,
            FenceDaemon::Gatewayhub | FenceDaemon::Tradehub | FenceDaemon::Datahub
        );
        assert_eq!(table(daemon, true).covers(keys), writer, "{daemon:?} and keys.db, mirror on");
    }
    for daemon in RESEARCH {
        assert!(!table(daemon, true).covers(Path::new("/srv/p/settings/db/vike.db")), "{daemon:?}");
    }
}

#[test]
fn every_daemon_reads_the_settings_rows_and_only_the_stores_writers_write_them() {
    let rows = Path::new("/srv/p/settings/rows/settings.db");
    for daemon in ALL {
        let fence = table(daemon, true);
        assert!(fence.covers(rows), "{daemon:?} reads the settings rows");
        let writer = matches!(
            daemon,
            FenceDaemon::Gatewayhub | FenceDaemon::Tradehub | FenceDaemon::Datahub
        );
        assert_eq!(fence.covers_write(rows), writer, "{daemon:?} writes the settings rows");
    }
}

#[test]
fn the_state_root_is_written_only_by_the_daemons_that_keep_files_there() {
    let halt = Path::new("/srv/p/settings/state/HALT");
    for daemon in ALL {
        let keeps = matches!(
            daemon,
            FenceDaemon::Tradehub | FenceDaemon::Gatewayhub | FenceDaemon::Telegram
        );
        assert_eq!(table(daemon, true).covers(halt), keeps, "{daemon:?} and the state root");
    }
    let logs = Path::new("/srv/p/settings/state/logs/vike.log");
    for daemon in [FenceDaemon::Datahub, FenceDaemon::Backtesthub, FenceDaemon::Accesshub] {
        assert!(table(daemon, true).covers_write(logs), "{daemon:?} writes its log");
    }
    let trace = Path::new("/srv/p/settings/state/agent/mcp.jsonl");
    assert!(table(FenceDaemon::Mcp { trace: true }, true).covers_write(trace));
    assert!(
        !table(FenceDaemon::Mcp { trace: false }, true).covers(trace),
        "no transcript, no folder"
    );
    assert!(!table(FenceDaemon::Mcp { trace: true }, true).covers(halt));
}

/// The door's device registrations (`<state>/accesshub/devices.db`, row 11.3) are written by the door, and by no
/// daemon but those that write the whole state root; the door still covers no other part of it.
#[test]
fn the_doors_device_registrations_are_its_own_write() {
    let devices = Path::new("/srv/p/settings/state/accesshub/devices.db");
    let halt = Path::new("/srv/p/settings/state/HALT");
    for daemon in ALL {
        let fence = table(daemon, false);
        let writes = daemon == FenceDaemon::Accesshub || fence.covers_write(halt);
        assert_eq!(fence.covers_write(devices), writes, "{daemon:?} and the device registrations");
    }
    let door = table(FenceDaemon::Accesshub, false);
    assert!(!door.covers(halt), "the door reaches no other part of the state root");
    assert!(!door.covers(Path::new("/srv/p/settings/state/agent/mcp.jsonl")));
}

/// The backtesthub's save guard reads the runtime mounts (`vike_secrets::live_strategy::live_mounts_trading`): a
/// fence that hid them refused every save on a live box (`backtest.strategy_save.live_unread`, the CI box 2026-12-16). It
/// reads their own folder only and writes nothing there: not the order owners (decision 0113) nor a strategy's saved
/// state beside it in `strategy-state/`, and no other part of the state root.
#[test]
fn the_backtesthub_reads_the_runtime_mounts_and_nothing_else_of_the_state_root() {
    let state = Path::new("/srv/p/settings/state/strategy-state");
    let mounts = state.join("mounts/runtime_mounts.json");
    let fence = table(FenceDaemon::Backtesthub, false);
    assert!(fence.covers(&mounts), "the save guard reads the runtime mounts");
    assert!(!fence.covers_write(&mounts), "and writes nothing there");
    for hidden in ["order_owners.jsonl", "bybit__BTCUSDT__1m.json", "runtime_mounts.json"] {
        assert!(!fence.covers(&state.join(hidden)), "{hidden} is not the backtesthub's to read");
    }
    assert!(!fence.covers(Path::new("/srv/p/settings/state/HALT")));
    assert!(!fence.covers(Path::new("/srv/p/settings/state/accesshub/devices.db")));
    assert!(table(FenceDaemon::Tradehub, false).covers_write(&state.join("order_owners.jsonl")));
}

/// The ACTIVITY journal beside `settings/` (row 11.1) is written by the three hubs that record a person's writes, and
/// by no other daemon.
#[test]
fn the_activity_journal_is_written_by_the_three_hubs_alone() {
    let month = Path::new("/srv/p/activity/changes-2026-12.jsonl");
    for daemon in ALL {
        let hub = matches!(
            daemon,
            FenceDaemon::Tradehub | FenceDaemon::Datahub | FenceDaemon::Backtesthub
        );
        assert_eq!(
            table(daemon, false).covers_write(month),
            hub,
            "{daemon:?} and the activity journal"
        );
    }
}

#[test]
fn the_research_side_reaches_no_trading_port_and_no_unix_socket() {
    let fence = table(FenceDaemon::Backtesthub, true);
    let tcp = fence.tcp.expect("the backtesthub's TCP is governed");
    assert_eq!(tcp.bind, vec![7880], "its own default port");
    assert_eq!(tcp.connect, vec![7878, BUILDER_PORT], "the datahub and the builder, nothing else");
    assert!(fence.refuse_unix_sockets);
    for daemon in RESEARCH {
        let fence = table(daemon, true);
        assert!(fence.refuse_unix_sockets, "{daemon:?}");
        let tcp = fence.tcp.expect("governed");
        assert!(!tcp.connect.contains(&7883), "{daemon:?} dials no gatewayhub");
    }
    assert!(!table(FenceDaemon::Telegram, true).tcp.unwrap().connect.contains(&7880));
}

/// The MCP server dials its three hubs, and with a `config.hub_proxy` row the tunnel's one port they are reached
/// through (decision 0342): a proxied server is not refused at its first dial.
#[test]
fn the_mcp_server_dials_its_hubs_and_the_hub_proxy_when_one_is_set() {
    let bare = table(FenceDaemon::Mcp { trace: true }, true).tcp.expect("governed");
    let mut settings = Settings::default();
    settings.config.hub_proxy = Some("127.0.0.1:17877".parse().unwrap());
    let proxied = rules(
        FenceDaemon::Mcp { trace: true },
        Some(Path::new("/srv/p/settings")),
        &settings,
        &FenceExtras::default(),
        true,
    );
    let tcp = proxied.tcp.expect("governed");
    assert!(!bare.connect.contains(&17877), "no row, no proxy port");
    assert_eq!(tcp.connect, [bare.connect, vec![17877]].concat(), "the hubs, then the proxy");
}

/// The door (row 10.1) binds its own row's port and dials the two research hubs, nothing else; it reads its TLS
/// files and writes none of them; no row, no listener.
#[test]
fn the_door_binds_its_row_dials_two_hubs_and_only_reads_its_tls_files() {
    let bare = table(FenceDaemon::Accesshub, true).tcp.expect("governed");
    assert!(bare.bind.is_empty(), "no `config.accesshub_addr` row: no listener");
    let mut settings = Settings::default();
    settings.config.accesshub_addr = Some("0.0.0.0:9443".to_string());
    settings.config.accesshub_tls_cert = Some(PathBuf::from("/srv/tls/door.pem"));
    settings.config.accesshub_tls_client_ca = Some(PathBuf::from("/srv/tls/ca.crt"));
    let fence = rules(
        FenceDaemon::Accesshub,
        Some(Path::new("/srv/p/settings")),
        &settings,
        &FenceExtras::default(),
        true,
    );
    let tcp = fence.tcp.as_ref().expect("governed");
    assert_eq!(tcp.bind, vec![9443]);
    assert_eq!(tcp.connect, vec![7878, 7880], "the datahub and the backtesthub, nothing else");
    assert!(fence.refuse_unix_sockets);
    for file in ["/srv/tls/door.pem", "/srv/tls/ca.crt"] {
        assert!(fence.covers(Path::new(file)), "{file} is read");
        assert!(!fence.covers_write(Path::new(file)), "{file} is never written");
    }
    assert!(!fence.covers(Path::new("/srv/tls/other.key")), "the file, not its folder");
    for denied in [
        "/proc/1/environ",
        "/srv/p/data/x",
        "/srv/p/users/u/strategies/s.rs",
        "/srv/p/settings/db/keys.db",
    ] {
        assert!(!fence.covers(Path::new(denied)), "{denied}");
    }
}

/// the CI box 2026-12-11: fenced without `<exe_dir>/../lib`, the gatewayhub could not load `libfcshim.so` and FXCM stopped.
#[test]
fn the_gatewayhub_reads_the_lib_folder_beside_its_binary_and_no_research_daemon_does() {
    let exe = std::env::current_exe().expect("the test binary");
    let shim = exe
        .parent()
        .and_then(Path::parent)
        .expect("two levels up")
        .join("lib")
        .join("libfcshim.so");
    assert!(table(FenceDaemon::Gatewayhub, true).covers(&shim));
    assert!(!table(FenceDaemon::Gatewayhub, true).covers_write(&shim));
    for daemon in RESEARCH {
        assert!(!table(daemon, true).covers(&shim), "{daemon:?}");
    }
}

#[test]
fn the_gatewayhub_governs_no_tcp_and_the_tradehub_keeps_its_unix_socket() {
    assert_eq!(table(FenceDaemon::Gatewayhub, true).tcp, None);
    assert!(!table(FenceDaemon::Gatewayhub, true).refuse_unix_sockets);
    let tradehub = table(FenceDaemon::Tradehub, true);
    assert!(!tradehub.refuse_unix_sockets);
    let tcp = tradehub.tcp.expect("governed");
    assert!(tcp.bind.is_empty(), "no `config.tradehub_addr` row: no listener");
    assert_eq!(tcp.connect, vec![DNS, HTTPS, 7878, BUILDER_PORT, 7883]);
}

#[test]
fn a_row_moves_the_port_and_the_roots_extras_join_the_arm() {
    let mut settings = Settings::default();
    settings.config.backtest_addr = Some("127.0.0.1:9880".to_string());
    settings.config.datahub_addr = Some("[::1]:9878".to_string());
    let extras = FenceExtras {
        read: vec![PathBuf::from("/opt/extra")],
        bind: vec![9999],
        ..FenceExtras::default()
    };
    let fence = rules(
        FenceDaemon::Backtesthub,
        Some(Path::new("/srv/p/settings")),
        &settings,
        &extras,
        true,
    );
    let tcp = fence.tcp.as_ref().expect("governed");
    assert_eq!(tcp.bind, vec![9880, 9999]);
    assert_eq!(tcp.connect, vec![BUILDER_PORT, 9878]);
    assert!(fence.covers(Path::new("/opt/extra/a")));
}

#[test]
fn an_address_row_names_its_port() {
    assert_eq!(port_of("127.0.0.1:9879"), Some(9879));
    assert_eq!(port_of("[::1]:9880"), Some(9880));
    assert_eq!(port_of(" localhost:9881 "), Some(9881));
    assert_eq!(port_of("no-port"), None);
}

#[test]
fn the_switch_names_daemons_by_their_words_and_no_row_names_none() {
    let mut settings = Settings::default();
    for daemon in ALL {
        assert!(!enabled(daemon, &settings), "{daemon:?}: no row fences no daemon");
    }
    settings.config.daemon_fence = Some(" backtesthub , telegram".to_string());
    for daemon in ALL {
        let named = matches!(daemon, FenceDaemon::Backtesthub | FenceDaemon::Telegram);
        assert_eq!(enabled(daemon, &settings), named, "{daemon:?}");
    }
    assert!(
        would_apply(FenceDaemon::Tradehub, None, &settings, &FenceExtras::default())
            .starts_with("Tradehub: writes")
    );
}

#[test]
fn every_row_of_the_table_has_the_word_the_settings_row_takes() {
    let words: Vec<&str> = ALL.iter().map(|d| d.word()).collect();
    assert_eq!(
        words,
        vike_config::config::FENCEABLE_DAEMONS,
        "one word per row, in the table's order"
    );
}
