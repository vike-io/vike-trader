//! The daemon FENCE's negative controls, run as real processes (row 1.3; `vike_boot::fence`'s table,
//! `vike_sandbox::daemon_fence`'s mechanism): this binary spawns itself, and the child BOOTS as the backtesthub does —
//! its own device key and its hub keys read once from `keys.db`, then the fence closed at the boot's last step — and
//! tries every door the fence must shut, printing `<phase> <probe> allowed|refused(EACCES)|failed: <why>`.
//!
//! - **control**, before the boot: every door is OPEN (so a refusal later is the fence's doing, not the box's).
//! - **fenced**, after it: `keys.db`, another daemon's file in the state root, the market-data folder, a write
//!   outside the grants, a TCP port outside the list (connect and bind) and the gatewayhub's UNIX socket are refused;
//!   the settings rows, the datahub's port, its own port and the keys the boot read before the fence still answer, and
//!   a SECOND read of its device key is refused (the file is closed to it now).
//! - **threaded**, a second child that starts a thread before its boot: the fence cannot cover that thread, so the
//!   boot says the fence is ABSENT (the box's `flags.fence_required` is off) and names why.
//!
//! The split store is the real one `vike_secrets::create_store` makes, so this also proves the moved tables (the hub
//! key and the device key) are born in `keys.db`. Its own `main` (`harness = false`): a fence binds a SINGLE-threaded
//! process, and libtest runs every test on a thread of its own. It answers nextest's `--list` itself, as one test.

const NAME: &str = "daemon_fence";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    #[cfg(target_os = "linux")]
    linux::main(&args);
    #[cfg(not(target_os = "linux"))]
    println!("SKIP: the daemon fence is Linux's; here the boot says it is absent");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::io::ErrorKind;
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CHILD: &str = "--fenced-child";
    const THREADED: &str = "--threaded-child";
    /// A child that boots as the backtesthub and only reports what the switch did.
    const SWITCH_BACKTESTHUB: &str = "--switch-backtesthub";
    /// A child that boots as the Telegram channel and only reports what the switch did.
    const SWITCH_TELEGRAM: &str = "--switch-telegram";
    const HUB_KEY: &str = "A_DAEMON_HUB_KEY";
    /// A deployment name the child declares: its boot reads it before any fence and holds it.
    const DEPLOYMENT_KEY: &str = "VIKE_ALERT_TELEGRAM_TOKEN";
    const DEPLOYMENT_VALUE: &str = "the-deployment-value";

    pub fn main(args: &[String]) {
        match args.first().map(String::as_str) {
            Some(CHILD) => child(&args[1..], false),
            Some(THREADED) => child(&args[1..], true),
            Some(SWITCH_BACKTESTHUB) => switch_child(&args[1..], backtesthub()),
            Some(SWITCH_TELEGRAM) => switch_child(&args[1..], telegram()),
            _ => parent(),
        }
    }

    /// The backtesthub's fence declaration, as its root writes it.
    fn backtesthub() -> vike_boot::Fence {
        vike_boot::Fence::Daemon(vike_boot::FenceSpec {
            daemon: vike_boot::fence::FenceDaemon::Backtesthub,
            keys: vike_boot::OwnKeys {
                device: vike_boot::DeviceKeyRead::NamedElseBoxOwn {
                    person: "server",
                    device: "backtesthub",
                },
                hub: vike_boot::HubKeyRead::Family(|name| name == HUB_KEY),
            },
            extras: vike_boot::fence::FenceExtras::default(),
        })
    }

    /// The Telegram channel's, as its root writes it.
    fn telegram() -> vike_boot::Fence {
        vike_boot::Fence::Daemon(vike_boot::FenceSpec {
            daemon: vike_boot::fence::FenceDaemon::Telegram,
            keys: vike_boot::OwnKeys {
                device: vike_boot::DeviceKeyRead::Named { person: "owner", device: "telegram" },
                hub: vike_boot::HubKeyRead::Family(|_| false),
            },
            extras: vike_boot::fence::FenceExtras::default(),
        })
    }

    /// A test child's boot: the settings of the store the parent planted, `fence` as declared.
    fn boot_as(fence: vike_boot::Fence) -> Result<vike_boot::Booted, String> {
        let env: HashMap<String, String> = std::env::vars().collect();
        vike_boot::boot(&vike_boot::BootSpec {
            env: &env,
            cwd: None,
            identity: vike_boot::Identity { name: "daemon-fence-test" },
            removed_env: vike_boot::RemovedEnv::Ignore("a test child"),
            settings: vike_boot::SettingsLoad::Load,
            credentials: vike_boot::Credentials::DeferredNoVenueKeys(
                "the probes read through the handle",
                &[&[DEPLOYMENT_KEY]],
            ),
            log_home: vike_boot::LogHome::UnderSettings,
            disclosure: vike_boot::Disclosure::Skip("a test child"),
            fence,
        })
    }

    /// The switch's verdict for one daemon: `switch state <Off|Closed|Absent|…>` and whether `keys.db` still opens.
    fn switch_child(args: &[String], fence: vike_boot::Fence) {
        let settings = PathBuf::from(&args[0]);
        let booted = boot_as(fence).expect("the child boots");
        let state = match &booted.fence {
            vike_boot::fence::FenceState::Off(_) => "Off".to_string(),
            vike_boot::fence::FenceState::Closed(_) => "Closed".to_string(),
            other => format!("{other:?}"),
        };
        println!("switch state {state}");
        let keys = std::fs::read(settings.join("db").join("keys.db")).map(drop);
        println!("switch keys_db {}", verdict(keys));
        println!("switch deployment_key {}", deployment_key(&booted.store));
    }

    /// Whether the store answers the declared deployment name with its value: `allowed` or `missing`.
    fn deployment_key(store: &vike_secrets::CredentialStore) -> &'static str {
        let value = store
            .read(&vike_secrets::CredentialKeyScope::of([DEPLOYMENT_KEY]))
            .ok()
            .and_then(|read| read.into_map().get(DEPLOYMENT_KEY).cloned());
        if value.as_deref() == Some(DEPLOYMENT_VALUE) { "allowed" } else { "missing" }
    }

    /// A free loopback port, released (a race no test here depends on: every listener below is bound for good).
    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").expect("a port").local_addr().expect("its address").port()
    }

    fn parent() {
        if let Err(why) = vike_sandbox::probe() {
            println!("SKIP: this box cannot close a fence ({why}); nothing to prove here");
            return;
        }
        let dir = tempfile::tempdir().expect("a project");
        let project = dir.path().to_path_buf();
        let settings = project.join("settings");
        std::fs::create_dir_all(&settings).expect("settings");
        vike_secrets::create_store(settings.to_str()).expect("a split store");
        assert!(settings.join("rows").join("settings.db").is_file(), "the store is born split");

        // The keys the child signs with, both in `keys.db` (row 1.3): its device key and a hub key.
        vike_secrets::access::device_key_insert(
            &settings,
            "nk-fence",
            "server",
            "backtesthub",
            b"pkcs8-bytes",
        )
        .expect("a device key");
        let stamp = vike_secrets::ChangeStampCredential {
            actor: vike_change_journal::ChangeActor::cli("daemon-fence-test"),
            venue: "multi",
            tier: vike_change_journal::ChangeCredentialTier::NoTierPart,
            process: vike_change_journal::ChangeProcess::new("daemon-fence-test", 1, "0.0.0"),
            now_ms: 0,
        };
        vike_secrets::save_credentials_to_store(
            &settings,
            vike_secrets::StoreTable::HubKey,
            &[(HUB_KEY.to_string(), "the-hub-key-value".to_string())],
            vike_secrets::CredentialUpsertIntent::Add,
            stamp.clone(),
        )
        .expect("a hub key");
        // A deployment row the child declares, its value in `keys.db` (the fence closes it), whatever the write law
        // of this tree files: the fenced read proves the boot holds it.
        vike_secrets::save_credentials_to_store(
            &settings,
            vike_secrets::StoreTable::Credential,
            &[(DEPLOYMENT_KEY.to_string(), DEPLOYMENT_VALUE.to_string())],
            vike_secrets::CredentialUpsertIntent::Add,
            stamp,
        )
        .expect("a deployment row");
        vike_secrets::move_credential_to_keys_db_for_test(&settings, DEPLOYMENT_KEY);

        // The ports: the datahub's (allowed to dial), the child's own (allowed to bind), one of neither.
        let datahub = TcpListener::bind("127.0.0.1:0").expect("the datahub's listener");
        let datahub_port = datahub.local_addr().expect("address").port();
        let stranger = TcpListener::bind("127.0.0.1:0").expect("a stranger's listener");
        let stranger_port = stranger.local_addr().expect("address").port();
        let own_port = free_port();
        let other_bind = free_port();
        for (key, port) in [("datahub_addr", datahub_port), ("backtest_addr", own_port)] {
            vike_secrets::write_setting_row_in(
                &settings,
                vike_secrets::RowChange::Setting {
                    section: "config".into(),
                    key: key.into(),
                    // A settings row holds its value as JSON: an address is a JSON string.
                    value: format!("\"127.0.0.1:{port}\""),
                },
                std::time::Duration::from_secs(2),
                |_, _, _| Ok(()),
            )
            .expect("a port row");
        }

        // Another daemon's file in the state root, the market-data folder, and the gatewayhub's socket.
        let state = settings.join("state");
        std::fs::create_dir_all(&state).expect("state");
        std::fs::write(state.join("HALT"), b"another daemon's").expect("a state file");
        std::fs::create_dir_all(project.join("market_data")).expect("market data");
        std::fs::write(project.join("market_data").join("series"), b"bars").expect("a series");
        let socket = state.join("gatewayhub.sock");
        let _gatewayhub = UnixListener::bind(&socket).expect("the gatewayhub's socket");

        let spawn = |mode: &str| -> std::process::Output {
            Command::new(std::env::current_exe().expect("this binary"))
                .arg(mode)
                .arg(&settings)
                .arg(stranger_port.to_string())
                .arg(other_bind.to_string())
                .arg(datahub_port.to_string())
                .arg(own_port.to_string())
                .env_clear()
                .env("VIKE_SETTINGS_DIR", &settings)
                .env("PATH", "/usr/bin:/bin")
                .output()
                .expect("the child runs")
        };
        let run = |mode: &str| -> String {
            let out = spawn(mode);
            let report = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(
                out.status.success(),
                "the {mode} child failed: {}\n{report}\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            report
        };

        // The switch, OFF by default: no `config.daemon_fence` row fences no daemon, and its boot says so.
        let off = run(SWITCH_BACKTESTHUB);
        assert!(off.contains("switch state Off"), "no row fences no daemon:\n{off}");
        assert!(off.contains("switch keys_db allowed"), "an unfenced daemon opens keys.db:\n{off}");
        assert!(
            off.contains("switch deployment_key allowed"),
            "an unfenced daemon holds its deployment names from the boot too:\n{off}"
        );
        // ON for the backtesthub alone: the row names it, and the Telegram channel stays unfenced.
        vike_secrets::write_setting_row_in(
            &settings,
            vike_secrets::RowChange::Setting {
                section: "config".into(),
                key: "daemon_fence".into(),
                value: "\"backtesthub\"".into(),
            },
            std::time::Duration::from_secs(2),
            |_, _, _| Ok(()),
        )
        .expect("the switch row");
        let other = run(SWITCH_TELEGRAM);
        assert!(
            other.contains("switch state Off"),
            "a daemon the row does not name stays off:\n{other}"
        );
        assert!(other.contains("switch keys_db allowed"), "and opens keys.db:\n{other}");

        let report = run(CHILD);
        let verdict = |phase: &str, probe: &str| -> String {
            let prefix = format!("{phase} {probe} ");
            report
                .lines()
                .find_map(|l| l.strip_prefix(&prefix))
                .unwrap_or_else(|| panic!("no `{phase} {probe}` line:\n{report}"))
                .to_string()
        };
        let shut = [
            "keys_db",
            "another_daemons_state",
            "market_data",
            "write_outside",
            "connect_stranger",
            "bind_other",
            "unix_gatewayhub",
        ];
        for probe in shut {
            assert_eq!(
                verdict("control", probe),
                "allowed",
                "{probe} must be open before the fence:\n{report}"
            );
            assert_eq!(
                verdict("fenced", probe),
                "refused(EACCES)",
                "{probe} must be shut by the fence:\n{report}"
            );
        }
        let still = [
            "settings_rows",
            "connect_datahub",
            "bind_own",
            "device_key_at_boot",
            "hub_key_at_boot",
            "deployment_key_at_boot",
        ];
        for probe in still {
            assert_eq!(verdict("fenced", probe), "allowed", "{probe} must still answer:\n{report}");
        }
        assert_eq!(verdict("fenced", "fence"), "closed", "the boot closed the fence");
        assert!(
            verdict("fenced", "device_key_again").starts_with("refused"),
            "the device key's file is closed after the boot: {}",
            verdict("fenced", "device_key_again")
        );

        let threaded = run(THREADED);
        assert!(
            threaded
                .lines()
                .any(|l| l.starts_with("threaded fence absent") && l.contains("thread")),
            "a thread started before the boot leaves the fence absent, said by name:\n{threaded}"
        );

        // The box's `flags.fence_required` row turns the same absent fence into a refused boot.
        vike_secrets::write_setting_row_in(
            &settings,
            vike_secrets::RowChange::Setting {
                section: "flags".into(),
                key: "fence_required".into(),
                value: "true".into(),
            },
            std::time::Duration::from_secs(2),
            |_, _, _| Ok(()),
        )
        .expect("the row");
        let refused = spawn(THREADED);
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(
            !refused.status.success() && said.contains("fence_required"),
            "a box that requires the fence refuses a daemon it cannot fence: {}\n{said}",
            refused.status
        );
        drop((datahub, stranger));
        println!("ok: {}", super::NAME);
    }

    /// One probe's verdict: `allowed`, `refused(EACCES)` (the fence's answer), or `failed: <why>` (anything else).
    fn verdict(result: std::io::Result<()>) -> String {
        match result {
            Ok(()) => "allowed".to_string(),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => "refused(EACCES)".to_string(),
            Err(e) => format!("failed: {e}"),
        }
    }

    /// The ports a child is handed: a stranger's (dialled), one to bind that is not its own, the datahub's (its
    /// `config.datahub_addr` row) and its own (its `config.backtest_addr` row).
    struct Ports {
        stranger: u16,
        other_bind: u16,
        datahub: u16,
        own: u16,
    }

    fn probes(settings: &Path, ports: &Ports, phase: &str) {
        let project = settings.parent().expect("a project");
        let read = |p: PathBuf| std::fs::read(p).map(drop);
        let probe = |name: &str, result: std::io::Result<()>| {
            println!("{phase} {name} {}", verdict(result))
        };
        probe("settings_rows", read(settings.join("rows").join("settings.db")));
        probe("keys_db", read(settings.join("db").join("keys.db")));
        probe("another_daemons_state", read(settings.join("state").join("HALT")));
        probe("market_data", read(project.join("market_data").join("series")));
        probe("write_outside", std::fs::write(project.join("market_data").join("planted"), b"x"));
        probe("connect_datahub", TcpStream::connect(("127.0.0.1", ports.datahub)).map(drop));
        probe("connect_stranger", TcpStream::connect(("127.0.0.1", ports.stranger)).map(drop));
        probe("bind_own", TcpListener::bind(("127.0.0.1", ports.own)).map(drop));
        probe("bind_other", TcpListener::bind(("127.0.0.1", ports.other_bind)).map(drop));
        probe(
            "unix_gatewayhub",
            UnixStream::connect(settings.join("state").join("gatewayhub.sock")).map(drop),
        );
    }

    fn child(args: &[String], threaded: bool) {
        let settings = PathBuf::from(&args[0]);
        let port = |at: usize| -> u16 { args[at].parse().expect("a port") };
        let ports =
            Ports { stranger: port(1), other_bind: port(2), datahub: port(3), own: port(4) };
        // Every control probe closes what it opened, so none is a descriptor the fence would find open.
        if !threaded {
            probes(&settings, &ports, "control");
        }
        let _spinner = threaded.then(|| std::thread::spawn(std::thread::park));
        let env: HashMap<String, String> = std::env::vars().collect();
        let booted = vike_boot::boot(&vike_boot::BootSpec {
            env: &env,
            cwd: None,
            identity: vike_boot::Identity { name: "daemon-fence-test" },
            removed_env: vike_boot::RemovedEnv::Ignore("a test child"),
            settings: vike_boot::SettingsLoad::Load,
            credentials: vike_boot::Credentials::DeferredNoVenueKeys(
                "the probes read through the handle",
                &[&[DEPLOYMENT_KEY]],
            ),
            log_home: vike_boot::LogHome::UnderSettings,
            disclosure: vike_boot::Disclosure::Skip("a test child"),
            fence: vike_boot::Fence::Daemon(vike_boot::FenceSpec {
                daemon: vike_boot::fence::FenceDaemon::Backtesthub,
                keys: vike_boot::OwnKeys {
                    device: vike_boot::DeviceKeyRead::NamedElseBoxOwn {
                        person: "server",
                        device: "backtesthub",
                    },
                    hub: vike_boot::HubKeyRead::Family(|name| name == HUB_KEY),
                },
                extras: vike_boot::fence::FenceExtras::default(),
            }),
        })
        .expect("the child boots");
        if threaded {
            match &booted.fence {
                vike_boot::fence::FenceState::Absent(why) => {
                    println!("threaded fence absent: {why}")
                }
                other => println!("threaded fence not absent: {other:?}"),
            }
            return;
        }
        match &booted.fence {
            vike_boot::fence::FenceState::Closed(what) => {
                println!("fenced fence closed");
                println!("fenced rules {what}");
            }
            other => println!("fenced fence {other:?}"),
        }
        probes(&settings, &ports, "fenced");
        let held = booted.device_key.as_ref().is_some_and(|read| {
            read.as_ref().is_ok_and(|row| row.as_ref().is_some_and(|r| r.key_id == "nk-fence"))
        });
        println!("fenced device_key_at_boot {}", if held { "allowed" } else { "missing" });
        let hub = booted
            .store
            .hub_keys(|name| name == HUB_KEY)
            .ok()
            .and_then(|read| read.secrets.into_map().get(HUB_KEY).cloned());
        println!(
            "fenced hub_key_at_boot {}",
            if hub.as_deref() == Some("the-hub-key-value") { "allowed" } else { "missing" }
        );
        println!("fenced deployment_key_at_boot {}", deployment_key(&booted.store));
        let again = vike_secrets::access::device_key_named(&settings, "server", "backtesthub");
        println!(
            "fenced device_key_again {}",
            match again {
                Ok(_) => "allowed".to_string(),
                Err(e) => format!("refused: {e}"),
            }
        );
    }
}
