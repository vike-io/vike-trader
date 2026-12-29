use std::net::TcpStream;

use vike_hub_protocol::socks5::{REPLY_HOST_UNREACHABLE, REPLY_SUCCEEDED, accept_connect, reply};

use super::*;

/// A run that says nothing: these tests read what it did, not what it said.
const QUIET: Words<'static> = Words { say: &nothing, warn: &nothing, inherit: false };

fn nothing(_: &str) {}

/// **The tunnel is ONE `-D` on this box's loopback** (decision 0342), whatever the hubs: every hub rides it. The
/// server's hub ports it carries are still the node's first, then the datahub's and the backtesthub's, none twice.
#[test]
fn the_tunnel_is_one_socks_port_on_loopback() {
    assert_eq!(forward_args(17877), ["-D", "127.0.0.1:17877"]);
    assert_eq!(forward_ports(17879), [17879, DEFAULT_DATAHUB_PORT, DEFAULT_BACKTEST_PORT]);
    assert_eq!(forward_ports(DEFAULT_BACKTEST_PORT), [DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT]);
}

/// The row's words say how the server is reached (ssh on its RECORDED server port, or the cloud) and the LOCAL port; a
/// record that names no server port says none rather than guessing 22, and a proxy off loopback, which is no tunnel
/// of this box, is named whole.
#[test]
fn hub_proxy_words_say_how_the_server_is_reached_and_the_local_port() {
    let proxy = tunnel_proxy(7877);
    assert_eq!(
        hub_proxy_words(proxy, HubProxyTunnel::Ssh { server_port: Some(2222) }),
        "connected over ssh (server port 2222), local port 7877"
    );
    assert_eq!(
        hub_proxy_words(proxy, HubProxyTunnel::Ssh { server_port: None }),
        "connected over ssh, local port 7877"
    );
    assert_eq!(
        hub_proxy_words(proxy, HubProxyTunnel::Cloud),
        "connected through the cloud, local port 7877"
    );
    assert_eq!(
        hub_proxy_words(proxy, HubProxyTunnel::Unrecorded),
        "local port 7877, no tunnel recorded on it"
    );
    let far: SocketAddr = "<host>:1080".parse().expect("an IP and a port");
    assert_eq!(
        hub_proxy_words(far, HubProxyTunnel::Ssh { server_port: Some(22) }),
        "every hub goes through the proxy at <host>:1080"
    );
}

/// The server's ssh port is the `port` line of `ssh -G`'s output (a `Port` of `~/.ssh/config` lands there), and an
/// output with none, or a value that is no port, names none.
#[test]
fn the_ssh_port_is_the_port_line_ssh_resolves() {
    let config = "user alex\nhostname 203.0.113.7\nport 2222\nproxyjump none\n";
    assert_eq!(ssh_config_port(config), Some(2222));
    assert_eq!(ssh_config_port("hostname x\r\nport 22\r\n"), Some(22), "Windows line ends");
    assert_eq!(ssh_config_port("user alex\nhostname x\n"), None);
    assert_eq!(ssh_config_port("port 70000\n"), None, "no port past 65535");
    assert_eq!(ssh_config_port("portforward yes\n"), None, "another keyword");
}

/// The tunnel a row is, read off the records: the cloud tunnel's or the ssh tunnel's whose port it names, with the
/// ssh port its record names (2222 here, a `Port` of `~/.ssh/config`) or none for a record from before it was
/// recorded, and neither tunnel when no record names the row's port.
#[test]
fn hub_proxy_tunnel_is_the_recorded_tunnel_on_the_rows_port() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let state = Some(dir.path());
    assert_eq!(hub_proxy_tunnel(state, tunnel_proxy(7877)), HubProxyTunnel::Unrecorded);
    assert_eq!(hub_proxy_tunnel(None, tunnel_proxy(7877)), HubProxyTunnel::Unrecorded);
    record_tunnel(state, "user@the CI box", 7879, 7877, Some(2222), 0, &QUIET);
    let ssh = HubProxyTunnel::Ssh { server_port: Some(2222) };
    assert_eq!(hub_proxy_tunnel(state, tunnel_proxy(7877)), ssh);
    assert_eq!(hub_proxy_tunnel(state, tunnel_proxy(7878)), HubProxyTunnel::Unrecorded);
    let record = tunnel_record_path(state).expect("a state dir names a record");
    std::fs::write(&record, r#"{"host":"user@the CI box","port":7879,"local_port":7877,"raised_ms":0}"#)
        .expect("an old record written");
    let old = HubProxyTunnel::Ssh { server_port: None };
    assert_eq!(hub_proxy_tunnel(state, tunnel_proxy(7877)), old, "an old record names no ssh port");
    let cloud = cloud_tunnel::cloud_tunnel_record_path(dir.path());
    let body = vike_hub_protocol::device::CloudTunnelRecord {
        door: "https://cloud.example".to_string(),
        raised_ms: 0,
        port: 7878,
    };
    std::fs::create_dir_all(cloud.parent().expect("node/")).expect("node/ made");
    std::fs::write(&cloud, serde_json::to_string(&body).expect("a record")).expect("written");
    assert_eq!(hub_proxy_tunnel(state, tunnel_proxy(7878)), HubProxyTunnel::Cloud);
}

/// The forking ssh line is the one every box but Windows always ran, plus `Compression=yes` (the
/// module doc: a Studio answer is JSON over a slow link) and `ExitOnForwardFailure=yes` (a taken port
/// fails ssh). The other trades `-f` for `BatchMode`, and keeps the `-D` spec `disconnect` finds it by.
#[test]
fn the_forking_ssh_line_compresses_and_the_other_trades_the_flag_for_batch_mode() {
    let forked = ssh_args("user@the CI box", 17877, true).join(" ");
    assert_eq!(
        forked,
        "-N -f -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 -o ServerAliveCountMax=3 \
         -o Compression=yes -D 127.0.0.1:17877 user@the CI box"
    );
    assert_eq!(
        ssh_args("user@the CI box", 17877, false).join(" "),
        forked.replace("-f ", "-o BatchMode=yes ")
    );
}

/// The launcher's script names the program and the arguments' one command line each as one literal, its own
/// single quotes doubled, and says what its exit means: ssh's own, or that it stopped ssh at the limit.
#[test]
fn the_launcher_script_quotes_each_argument_and_stops_ssh_at_the_limit() {
    let script = detached_script("ssh", &["-N".to_string(), "o'brien@host".to_string()]);
    assert!(script.contains("-ArgumentList '-N o''brien@host';"), "{script}");
    assert!(script.contains("Start-Process 'ssh' -WindowStyle Hidden -PassThru"), "{script}");
    let record = "C:\\Users\\John O\u{2019}Brien\\settings\\state\\node\\cloud_tunnel.json";
    let tunnel = detached_script(
        "C:\\Users\\John O\u{2019}Brien\\vike-trader.exe",
        &["--cloud-tunnel".to_string(), "--record".to_string(), record.to_string()],
    );
    assert!(
        tunnel.contains(
            "Start-Process 'C:\\Users\\John O\u{2019}\u{2019}Brien\\vike-trader.exe' -WindowStyle"
        ),
        "{tunnel}"
    );
    assert!(
        tunnel.contains(
            "-ArgumentList '--cloud-tunnel --record \
             \"C:\\Users\\John O\u{2019}\u{2019}Brien\\settings\\state\\node\\cloud_tunnel.json\"';"
        ),
        "a path with a space reaches the program as one argument: {tunnel}"
    );
    assert!(script.contains("WaitForExit(30000)) { exit $p.ExitCode }"), "{script}");
    assert!(script.ends_with(&format!("-Force; exit {TUNNEL_GAVE_UP}")), "{script}");
    assert!(!script.contains('"'), "no argument there needs quoting: {script}");
    assert!(LAUNCHER_WAIT > TUNNEL_WAIT, "the launcher must be the one to stop ssh");
}

/// The command line quotes exactly the arguments that need it: a space, a double quote, a trailing backslash under
/// quotes, nothing at all; a bare backslash path is left as it is.
#[test]
fn the_command_line_quotes_a_space_a_quote_and_a_trailing_backslash() {
    let line = |args: &[&str]| {
        windows_command_line(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    };
    assert_eq!(
        line(&["--record", "C:\\Users\\John Smith\\cloud_tunnel.json"]),
        "--record \"C:\\Users\\John Smith\\cloud_tunnel.json\""
    );
    assert_eq!(line(&["say \"hi\""]), "\"say \\\"hi\\\"\"");
    assert_eq!(line(&["C:\\my dir\\"]), "\"C:\\my dir\\\\\"");
    assert_eq!(line(&["C:\\plain\\"]), "C:\\plain\\");
    assert_eq!(line(&["a\\\"b"]), "\"a\\\\\\\"b\"");
    assert_eq!(line(&["", "x"]), "\"\" x");
}

/// What `CommandLineToArgvW` reads out of a command line's arguments, written from its documented rules rather than
/// from the encoder: a blank outside quotes ends an argument, `2n` backslashes before a double quote are `n` and the
/// quote opens or closes, `2n + 1` are `n` and a literal quote, and any other backslash is itself.
fn argv_of(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.peek().is_none() {
            return args;
        }
        let (mut arg, mut quoted) = (String::new(), false);
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let mut run = 1;
                    while chars.next_if_eq(&'\\').is_some() {
                        run += 1;
                    }
                    let before_quote = chars.peek() == Some(&'"');
                    arg.extend(std::iter::repeat_n('\\', if before_quote { run / 2 } else { run }));
                    if before_quote && run % 2 == 1 {
                        arg.push('"');
                        chars.next();
                    }
                }
                '"' => quoted = !quoted,
                ' ' | '\t' if !quoted => break,
                c => arg.push(c),
            }
        }
        args.push(arg);
    }
}

/// Every argument comes back exactly as given, however it mixes spaces, tabs, quotes and backslashes.
#[test]
fn every_argument_reaches_the_child_exactly_as_given() {
    let cases: Vec<Vec<String>> = [
        &[
            "--cloud-tunnel",
            "tunnel",
            "https://door.example.org",
            "--record",
            "C:\\Users\\John Smith\\x.json",
        ][..],
        &["C:\\my dir\\", "C:\\plain\\", "\\\\server\\share dir\\\\"],
        &["say \"hi\"", "\"", "\\\"", "a\\\\\"b", "end\\"],
        &["", "tab\there", "  ", "John O\u{2019}Brien"],
    ]
    .iter()
    .map(|args| args.iter().map(|a| a.to_string()).collect())
    .collect();
    for args in cases {
        let line = windows_command_line(&args);
        assert_eq!(argv_of(&line), args, "{line}");
    }
}

/// An exit outranks ports that answer (they are then not ssh's), and time runs out only on a live
/// ssh that has not answered.
#[test]
fn a_tunnel_is_up_only_while_ssh_lives_and_every_port_answers() {
    let refused = |look: TunnelLook, needle: &str| match look {
        TunnelLook::Refused(why) => assert!(why.contains(needle), "{why}"),
        other => panic!("{other:?} is no refusal"),
    };
    assert_eq!(tunnel_look(None, true, false), TunnelLook::Up);
    assert_eq!(tunnel_look(None, true, true), TunnelLook::Up, "answered as time ran out");
    assert_eq!(tunnel_look(None, false, false), TunnelLook::Wait);
    refused(tunnel_look(None, false, true), "an ssh may be left running");
    refused(tunnel_look(Some(255), true, false), "exit 255");
    refused(tunnel_look(Some(255), false, true), "exit 255");
    refused(tunnel_look(Some(TUNNEL_GAVE_UP), false, false), "did not answer within 30s");
}

/// The wait over a real child, the launcher's shape, which only Windows runs in production: it ends
/// on the child's exit, on every port answering once, and at the deadline, where the child is stopped.
#[cfg(unix)]
#[test]
fn the_wait_ends_on_an_exit_on_every_port_and_at_the_deadline_with_the_child_stopped() {
    let shell = |script: &str| {
        Command::new("sh").args(["-c", script]).spawn().expect("a shell on the lane")
    };
    // `exec`: dash (the lanes' `sh`) forks a lone command, so a kill would stop only the shell and
    // orphan a `sleep` holding the test's stdout for 20s (nextest's LEAK). The child IS the sleeper.
    let sleeper = || shell("exec sleep 20");
    let never = |_: u16| false;
    let long = Duration::from_secs(20);

    let why = wait_for_forwards(&mut shell("exit 7"), vec![1], never, long).unwrap_err();
    assert!(why.starts_with("exit 7"), "{why}");

    let asked = std::cell::RefCell::new(Vec::new());
    let answers = |port: u16| {
        asked.borrow_mut().push(port);
        port == 1 || asked.borrow().len() > 3
    };
    let mut up = sleeper();
    assert_eq!(wait_for_forwards(&mut up, vec![1, 2], answers, long), Ok(()));
    assert_eq!(up.try_wait().expect("readable"), None, "an up tunnel is left running");
    assert_eq!(asked.borrow().iter().filter(|p| **p == 1).count(), 1, "asked until it answers");
    up.kill().expect("end the double");
    up.wait().expect("reap the double");

    let mut silent = sleeper();
    let why = wait_for_forwards(&mut silent, vec![1], never, Duration::from_millis(1)).unwrap_err();
    assert!(why.contains("did not answer in time"), "{why}");
    assert!(silent.try_wait().expect("readable").is_some(), "the child is gone");
}

/// The tunnel record round-trips through the shape `record_tunnel` writes, and a malformed file
/// reads as "no record" rather than as an error — it is a convenience file, and refusing to
/// disconnect because of a broken one would strand a tunnel.
///
/// ⚠ The scratch directory is a `tempfile::TempDir` bound FOR THE WHOLE SCOPE, not a
/// `remove_dir_all` at the end: cleanup that is not in a `Drop` does not run when the work panics.
///
/// A record written before decision 0342 (the three `-L` forwards) has no local port: it still reads as the host and
/// node port it names, and its local port as none.
#[test]
fn a_tunnel_record_round_trips_and_a_broken_one_is_simply_absent() {
    let dir = tempfile::TempDir::new().expect("a scratch directory");
    record_tunnel(Some(dir.path()), "the CI box", 17879, 17877, Some(2222), 1, &QUIET);
    let path = tunnel_record_path(Some(dir.path())).expect("a state dir names a record");
    assert_eq!(read_tunnel(&path), Some(("the CI box".to_string(), 17879)));
    assert_eq!(read_tunnel_local_port(&path), Some(17877));
    assert_eq!(read_tunnel_ssh_port(&path), Some(2222));
    record_tunnel(Some(dir.path()), "the CI box", 17879, 17877, None, 1, &QUIET);
    assert_eq!(read_tunnel_ssh_port(&path), None, "ssh did not say, so the record names none");

    std::fs::write(&path, r#"{"host":"the CI box","port":17879,"raised_ms":1}"#).unwrap();
    assert_eq!(read_tunnel(&path), Some(("the CI box".to_string(), 17879)), "an old record");
    assert_eq!(read_tunnel_local_port(&path), None, "an old record names no local port");

    std::fs::write(&path, "{ not json").unwrap();
    assert_eq!(read_tunnel(&path), None);
    assert_eq!(read_tunnel_local_port(&path), None);
    std::fs::write(&path, r#"{"host":"p"}"#).unwrap();
    assert_eq!(read_tunnel(&path), None, "a record with no port names no tunnel");
    std::fs::write(&path, r#"{"host":"p","port":17879,"local_port":70000}"#).unwrap();
    assert_eq!(read_tunnel_local_port(&path), None, "no port past 65535");
    assert_eq!(tunnel_record_path(None), None, "no project, no record");
}

/// A `greets` stub: a greeting from each hub port of `hubs`, a refused CONNECT from any other.
fn greeting_from(hubs: &'static [u16]) -> impl Fn(u16, u16) -> io::Result<()> {
    move |_, hub_port| {
        if hubs.contains(&hub_port) { Ok(()) } else { Err(io::ErrorKind::ConnectionRefused.into()) }
    }
}

/// **A second connect leaves a live tunnel of its own as it is**: only the recorded host and port, and only while
/// a hub greets through its recorded port. Another host's record, another port, a record of the old `-L` forwards
/// (no port), or no greeting (a reboot, a sleeping laptop, a server that refuses the forward) raise it again, which is
/// what ssh is there to accept or refuse.
#[test]
fn a_recorded_tunnel_is_up_only_for_its_own_host_and_port_with_a_hub_greeting() {
    let recorded = || Some(("app@box".to_string(), 17879));
    let asked = std::cell::Cell::new(0);
    let greets = |local: u16, _: u16| -> io::Result<()> {
        asked.set(local);
        Ok(())
    };
    let any = greeting_from(&[17879, DEFAULT_DATAHUB_PORT, DEFAULT_BACKTEST_PORT]);
    assert!(tunnel_is_up(recorded(), Some(17877), "app@box", 17879, greets));
    assert_eq!(asked.get(), 17877, "the hubs are asked through the recorded port");
    assert!(!tunnel_is_up(None, Some(17877), "app@box", 17879, &any), "no record of ours");
    assert!(!tunnel_is_up(recorded(), None, "app@box", 17879, &any), "an old record");
    assert!(!tunnel_is_up(recorded(), Some(17877), "other@box", 17879, &any), "another host");
    assert!(!tunnel_is_up(recorded(), Some(17877), "app@box", 9301, &any), "another port");
    let none = greeting_from(&[]);
    assert!(!tunnel_is_up(recorded(), Some(17877), "app@box", 17879, none), "no greeting");
}

/// **Any hub's greeting says the tunnel reaches the server** (decision 0342: one port carries every hub): the node is
/// asked first, then the datahub and the backtesthub, and the asking stops at the first greeting. A server whose
/// tradehub is down (an install without one, or its planned restart) still has its tunnel up, on Windows' wait and on a
/// second connect alike; one where no hub greets has none.
#[test]
fn any_hubs_greeting_is_up_the_node_asked_first() {
    let asked = std::cell::RefCell::new(Vec::new());
    let datahub_only = |local: u16, hub_port: u16| {
        asked.borrow_mut().push((local, hub_port));
        greeting_from(&[DEFAULT_DATAHUB_PORT])(local, hub_port)
    };
    assert!(tunnel_any_hub_greets(17877, 17879, datahub_only));
    assert_eq!(
        *asked.borrow(),
        [(17877, 17879), (17877, DEFAULT_DATAHUB_PORT)],
        "the node first, and no hub asked past the first greeting"
    );
    assert!(tunnel_any_hub_greets(17877, 17879, greeting_from(&[DEFAULT_BACKTEST_PORT])));
    assert!(!tunnel_any_hub_greets(17877, 17879, greeting_from(&[])), "no hub greets");
    assert!(
        !tunnel_any_hub_greets(17877, 17879, greeting_from(&[9301])),
        "only a port not carried"
    );
    let recorded = || Some(("app@box".to_string(), 17879));
    let datahub = greeting_from(&[DEFAULT_DATAHUB_PORT]);
    assert!(tunnel_is_up(recorded(), Some(17877), "app@box", 17879, datahub), "the tradehub down");
    let none = greeting_from(&[]);
    assert!(!tunnel_is_up(recorded(), Some(17877), "app@box", 17879, none), "no hub greets");
}

/// A one-connection SOCKS5 port that takes the probe's CONNECT, which must name `hub_port`, then `answer`s: its port.
fn socks_stub(hub_port: u16, answer: fn(&mut TcpStream)) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("the probe");
        assert_eq!(accept_connect(&mut sock).expect("a CONNECT"), hub_port);
        answer(&mut sock);
    });
    port
}

/// The stub hub's answer: the CONNECT granted, the `Hello` read, a `Welcome` back.
fn greet(sock: &mut TcpStream) {
    sock.write_all(&reply(REPLY_SUCCEEDED)).expect("the reply");
    read_frame_raw(sock).expect("the Hello");
    let welcome = HandshakeReply::Welcome {
        proto_version: 1,
        features: Vec::new(),
        nonce: None,
        catalog: None,
    };
    write_frame(sock, &welcome).expect("the Welcome");
}

/// **Only a hub's greeting through the port says a tunnel carries**: a `Welcome` is up; a CONNECT refused with a code
/// (the cloud tunnel's door not reached), a CONNECT answered with a CLOSE (OpenSSH, when the server refuses the
/// channel: it holds its success until then), or a tunnel that opens and says nothing is not.
#[test]
fn only_a_hubs_greeting_through_the_port_is_up() {
    tunnel_hub_greets(socks_stub(17879, greet), 17879).expect("a Welcome");
    let unreached = socks_stub(17878, |s| s.write_all(&reply(REPLY_HOST_UNREACHABLE)).unwrap());
    let why = tunnel_hub_greets(unreached, 17878).expect_err("the door not reached");
    assert!(why.to_string().contains("0x04 (host unreachable)"), "{why}");
    let closed = socks_stub(17879, |_| {});
    tunnel_hub_greets(closed, 17879).expect_err("a CONNECT the server refused, closed");
    let silent = socks_stub(17879, |s| s.write_all(&reply(REPLY_SUCCEEDED)).unwrap());
    tunnel_hub_greets(silent, 17879).expect_err("a tunnel open with no hub behind it");
}

/// **The readiness a connect asks is a hub's greeting through the recorded port**: an ssh whose server refuses the
/// forward (OpenSSH CLOSES the CONNECT) is not up, though its port answers; one through which the node greets is.
#[test]
fn a_tunnel_whose_server_closes_the_connect_is_not_up() {
    let recorded = || Some(("app@box".to_string(), 17879));
    let probe = tunnel_hub_greets;
    let closed = socks_stub(17879, |_| {});
    assert!(!tunnel_is_up(recorded(), Some(closed), "app@box", 17879, probe), "closed is not up");
    let greets = socks_stub(17879, greet);
    assert!(tunnel_is_up(recorded(), Some(greets), "app@box", 17879, probe), "a greeting is up");
}

/// The port is one free on loopback, the recorded one first; one another program holds is never chosen, the
/// recorded one included.
#[test]
fn the_tunnel_port_is_a_free_one_the_recorded_first() {
    let port = tunnel_port(0);
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("it was free");
    assert_ne!(tunnel_port(0), port, "a held port is not chosen");
    assert_ne!(tunnel_port(port), port, "nor a held recorded one");
    drop(held);
    // A port the system handed out and let go at once (the listener ends with the closure): free, not 7877.
    let recorded = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|l| l.local_addr())
        .expect("a port")
        .port();
    assert_eq!(tunnel_port(recorded), recorded, "the recorded port, free, is kept");
}

/// A tunnelled connect's rows name each hub as the SERVER does, the backtest hub's too, and then the tunnel's port as
/// `config.hub_proxy`; a direct dial files the two rows it always filed and no proxy, its backtest hub only asked.
#[test]
fn a_tunnelled_connect_files_every_hub_as_the_server_names_it() {
    let (device, _) = DeviceKey::generate().unwrap();
    let hub = |hub_port| tunnel_hub(17877, hub_port);
    let tunnelled = Attached {
        device: device.clone(),
        dial: hub(17879).target,
        datahub_dial: hub(DEFAULT_DATAHUB_PORT).target,
        backtest_dial: hub(DEFAULT_BACKTEST_PORT).target,
        proxy: hub(17879).proxy,
    };
    assert_eq!(
        tunnelled.dial_rows(),
        [
            (DIAL_ADDRESS_KEY, "localhost:17879".to_string()),
            (DATAHUB_DIAL_KEY, format!("localhost:{DEFAULT_DATAHUB_PORT}")),
            (BACKTEST_DIAL_KEY, format!("localhost:{DEFAULT_BACKTEST_PORT}")),
            (HUB_PROXY_KEY, "127.0.0.1:17877".to_string()),
        ]
    );
    assert_eq!(tunnelled.proxy, Some(SocketAddr::from(([127, 0, 0, 1], 17877))));
    let direct = Attached {
        device,
        dial: "box:17879".into(),
        datahub_dial: "box:17878".into(),
        backtest_dial: "box:17880".into(),
        proxy: None,
    };
    assert_eq!(
        direct.dial_rows(),
        [(DIAL_ADDRESS_KEY, "box:17879".to_string()), (DATAHUB_DIAL_KEY, "box:17878".to_string())]
    );
}

/// **A new `connect` REPLACES the tunnel record, never truncates it in place**: a crash mid-write leaves the
/// last forward on record (a torn file reads as no record, and `disconnect` then cannot close it). A hard link
/// to the old record still holds every old byte after the next one is written.
#[test]
fn a_tunnel_record_never_writes_into_the_old_one() {
    let dir = tempfile::TempDir::new().expect("a scratch directory");
    record_tunnel(Some(dir.path()), "the CI box", 17879, 17877, Some(22), 1, &QUIET);
    let path = tunnel_record_path(Some(dir.path())).expect("a state dir names a record");
    let old = std::fs::read(&path).unwrap();
    let witness = dir.path().join("old-tunnel.json");
    std::fs::hard_link(&path, &witness).unwrap();
    record_tunnel(Some(dir.path()), "the latency box", 17880, 17878, Some(22), 2, &QUIET);
    assert_eq!(std::fs::read(&witness).unwrap(), old, "the old file was never written into");
    assert_eq!(read_tunnel(&path), Some(("the latency box".to_string(), 17880)));
    assert_eq!(read_tunnel_local_port(&path), Some(17878));
}

/// The remote command registers this box's PUBLIC key with the server project's own `vike-trader`
/// against its own settings, as the owner's device at the role admin, and a path that could break
/// out of the single quotes is refused before anything is sent.
#[test]
fn the_remote_command_registers_with_the_projects_own_cli_and_a_hostile_path_is_refused() {
    assert_eq!(
        remote_command("/srv/vike-<unit>/", "laptop").unwrap(),
        "VIKE_SETTINGS_DIR='/srv/vike-<unit>/settings' '/srv/vike-<unit>/bin/vike-trader' access \
         add owner laptop --role admin"
    );
    for bad in ["relative/path", "/srv/it's", "/srv/a b", "/srv/$(id)", "/srv/`id`", "", "~/v"] {
        let err = remote_command(bad, "pc").unwrap_err();
        assert_eq!(err.rung, Rung::Usage, "{bad}");
        assert!(
            err.message.contains("--server-project") && err.message.contains("Nothing was sent"),
            "{bad}"
        );
    }
    let args = fetch_args("my-node", "CMD");
    assert_eq!(args, ["-T", "-o", "ConnectTimeout=15", "my-node", "CMD"]);
}

/// `--local-server` registers in the container (`docker exec -i`, the container's own settings
/// pointer, the pipe passed) or in the project folder (its `bin/vike-trader`, aimed at its
/// `settings/`), and refuses a relative folder or a container name that reads as a flag before
/// anything runs.
#[test]
fn the_local_server_registers_in_its_container_or_its_folder() {
    let argv = |c: &Command| -> Vec<String> {
        std::iter::once(c.get_program())
            .chain(c.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let docker = local_command("docker:vike", "pc").unwrap();
    assert_eq!(
        argv(&docker).join(" "),
        "docker exec -i vike /opt/vike/bin/vike-trader access add owner pc --role admin"
    );
    assert_eq!(docker.get_envs().count(), 0);
    let folder = local_command("/srv/vike", "pc").unwrap();
    assert_eq!(
        argv(&folder).join(" "),
        "/srv/vike/bin/vike-trader access add owner pc --role admin"
    );
    let envs: Vec<_> = folder.get_envs().collect();
    assert_eq!(
        envs,
        [(
            std::ffi::OsStr::new(vike_paths::state_path::SETTINGS_DIR_ENV),
            Some(Path::new("/srv/vike/settings").as_os_str())
        )]
    );
    for bad in ["docker:", "docker:-it", "relative/vike", ""] {
        let err = local_command(bad, "pc").unwrap_err().message;
        assert!(err.contains("--local-server") && err.contains("Nothing was sent"), "{bad}");
    }
}

/// The registration sends the device key's PUBLIC half, one line of 64 lower-case hex, to the
/// command's stdin, and a command that fails is a refusal naming where. With no terminal
/// (`inherit: false`, the desktop) the child's own words come back through `say`, both streams.
#[cfg(unix)]
#[test]
fn the_public_key_goes_to_the_commands_stdin_and_a_failure_is_named() {
    let (key, _) = DeviceKey::generate().unwrap();
    let out = tempfile::NamedTempFile::new().unwrap();
    let mut cat = Command::new("/bin/sh");
    cat.args(["-c", &format!("cat > '{}'", out.path().display())]);
    send_public_key(cat, "here", &key, "pc", &QUIET).unwrap();
    let sent = std::fs::read_to_string(out.path()).unwrap();
    assert_eq!(sent, format!("{}\n", vike_utility::hex::hex_lower(&key.public_key())));

    let said = std::cell::RefCell::new(Vec::<String>::new());
    let keep = |line: &str| said.borrow_mut().push(line.to_string());
    let words = Words { say: &keep, warn: &keep, inherit: false };
    let mut fail = Command::new("/bin/sh");
    fail.args(["-c", "cat > /dev/null; echo granted-not; echo refused-here >&2; exit 3"]);
    let err = send_public_key(fail, "box-x", &key, "pc", &words).unwrap_err();
    assert_eq!(err.rung, Rung::Connect);
    assert!(err.message.contains("box-x") && err.message.contains("exit 3"), "{}", err.message);
    assert_eq!(*said.borrow(), ["granted-not", "refused-here"], "the child's words, both streams");
}
