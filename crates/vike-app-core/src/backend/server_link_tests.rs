use super::*;

/// **The Server line takes what `vike-trader connect` takes, read by its parser**: the address line registers this PC
/// there, a bare ssh host raises the tunnel for the key it holds, and a web address is the research cloud's door (it
/// would otherwise read as a host called `https`).
#[test]
fn the_server_line_reads_as_vike_trader_connect_reads_its_target() {
    let Ok((host, BackendLink::Server(server))) =
        link_of_line("  app@203.0.113.7:/home/app/vike/ \n")
    else {
        panic!("an address line is a server to register with");
    };
    assert_eq!(host, "app@203.0.113.7");
    assert_eq!(
        server,
        BackendLinkAddress { host: "app@203.0.113.7".into(), project: "/home/app/vike".into() }
    );
    let Ok((host, BackendLink::Tunnel(tunnel))) = link_of_line("my-node") else {
        panic!("a bare host is the tunnel for the key this PC holds");
    };
    assert_eq!((host.as_str(), tunnel.as_str()), ("my-node", "my-node"));
    let Ok((door, BackendLink::Cloud(cloud))) = link_of_line(" https://example.com/ ") else {
        panic!("a web address is the research cloud's door");
    };
    assert_eq!((door.as_str(), cloud.as_str()), ("https://example.com", "https://example.com"));
    for bad in
        ["", "-oProxyCommand=x:/srv/vike", "app@host:relative/vike", "http://203.0.113.9:7879"]
    {
        assert!(link_of_line(bad).is_err(), "{bad:?}");
    }
}

/// Only a line that starts as an invitation enables the paste, and an invite run's output yields its line to
/// copy.
#[test]
fn only_an_invitation_enables_the_paste_and_an_invite_run_yields_its_line() {
    assert!(is_invitation("  vike-invite-1 app@box:/srv/vike 1a2b3c4d s k"));
    for not in ["", "vike-invite-1", "vike-invite-2 a b c d", "app@box:/srv/vike"] {
        assert!(!is_invitation(not), "{not:?}");
    }
    let lines = vec!["minting".to_string(), "vike-invite-1 a b c d".to_string()];
    assert_eq!(invitation_in(&lines), Some("vike-invite-1 a b c d"));
    assert_eq!(invitation_in(&lines[..1]), None);
}

/// The Access group's verbs run on the server over the owner's ssh with no prompt: `vikectl` for what
/// touches the ssh lines, the project's `vike-trader` for a role, and a word that could reach the remote
/// shell as anything but a name or a role is refused before anything runs.
#[test]
fn the_access_verbs_run_on_the_server_and_refuse_a_hostile_word() {
    let line = vike_client::attach::target::parse_server_line("app@box:/srv/vike").unwrap();
    let remote = |verb: BackendAccessVerb| {
        let args = access_args(&line, &verb).unwrap();
        assert_eq!(args[..6], ["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "app@box"]);
        args[6].clone()
    };
    let vikectl = "'/srv/vike/bin/vikectl' --project '/srv/vike' access";
    assert_eq!(remote(BackendAccessVerb::List), format!("{vikectl} list"));
    assert_eq!(
        remote(BackendAccessVerb::Invite { person: "alice".into(), role: "reader".into() }),
        format!("{vikectl} invite alice --role reader --host box")
    );
    // The invitation names the host this PC reached the server by; one that is no plain host is left to vikectl.
    let invite = |address: &str| {
        let line = vike_client::attach::target::parse_server_line(address).unwrap();
        let verb = BackendAccessVerb::Invite { person: "alice".into(), role: "reader".into() };
        access_args(&line, &verb).unwrap()[6].clone()
    };
    assert!(invite("203.0.113.7:/srv/vike").ends_with(" --role reader --host 203.0.113.7"));
    assert!(invite("app@vike.example.com:/srv/vike").ends_with(" --host vike.example.com"));
    for odd in ["app@box$(id):/srv/vike", "app@'box':/srv/vike", "app@_box:/srv/vike"] {
        assert!(invite(odd).ends_with(" invite alice --role reader"), "{odd}");
    }
    assert_eq!(
        remote(BackendAccessVerb::Revoke { who: "alice/macbook".into() }),
        format!("{vikectl} revoke alice/macbook")
    );
    assert_eq!(
        remote(BackendAccessVerb::Role { who: "alice".into(), role: "trader".into() }),
        "VIKE_SETTINGS_DIR='/srv/vike/settings' '/srv/vike/bin/vike-trader' access role alice trader"
    );
    for bad in [
        BackendAccessVerb::Invite { person: "Alice".into(), role: "reader".into() },
        BackendAccessVerb::Invite { person: "alice".into(), role: "trade".into() },
        BackendAccessVerb::Invite { person: "alice".into(), role: "observe".into() },
        BackendAccessVerb::Role { who: "alice; rm -rf /".into(), role: "admin".into() },
        BackendAccessVerb::Role { who: "alice/".into(), role: "admin".into() },
        BackendAccessVerb::Revoke { who: "$(id)".into() },
        BackendAccessVerb::Revoke { who: String::new() },
    ] {
        assert!(access_args(&line, &bad).is_err(), "{bad:?}");
    }
    // The refusal is built from `ROLES` and keeps its bytes.
    let refused = BackendAccessVerb::Invite { person: "alice".into(), role: "trade".into() };
    assert_eq!(
        access_args(&line, &refused).unwrap_err(),
        "a role is reader, backtester, trader or admin"
    );
}

/// The start-up tunnel is raised only when one was recorded with its port, the desktop dials through that port
/// (`config.hub_proxy`) and nothing answers there.
#[test]
fn a_recorded_tunnel_is_raised_only_when_its_silent_port_is_the_proxy() {
    let rec = || Some(("app@box".to_string(), 17877));
    let proxy = |port: u16| Some(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
    assert_eq!(tunnel_to_raise(rec(), proxy(17877), |_| false), Some("app@box".into()));
    assert_eq!(tunnel_to_raise(rec(), proxy(17877), |_| true), None, "already up");
    assert_eq!(tunnel_to_raise(rec(), proxy(17880), |_| false), None, "another tunnel's port");
    assert_eq!(tunnel_to_raise(rec(), None, |_| false), None, "a direct dial");
    assert_eq!(tunnel_to_raise(None, proxy(17877), |_| false), None, "no record");
    assert_eq!(tunnel_to_raise(Some((String::new(), 17877)), proxy(17877), |_| false), None);
}

/// **The start-up waits for a raised tunnel to answer, bounded**: the trading channel is dialled once right after, so
/// a port that answers at once is not waited on, one that answers later is waited for, one that never answers is given
/// up at the deadline, and a run that failed stops the wait at once.
#[test]
fn a_raised_tunnel_is_waited_for_until_it_answers_its_run_fails_or_the_deadline() {
    use std::cell::Cell;
    use std::time::Instant;
    let far = || Instant::now() + Duration::from_secs(60);
    let asked = &Cell::new(0_u32);
    let ask = |answer_on: u32| {
        move || {
            asked.set(asked.get() + 1);
            asked.get() >= answer_on
        }
    };
    assert!(tunnel_answers_by(far(), ask(1), || panic!("an answer is not waited on")));
    assert_eq!(asked.replace(0), 1, "asked once");
    assert!(tunnel_answers_by(far(), ask(4), || false), "answers on the fourth ask");
    assert_eq!(asked.replace(0), 4);
    let deadline = Instant::now() + 3 * TUNNEL_ANSWER_POLL;
    assert!(!tunnel_answers_by(deadline, ask(u32::MAX), || false), "never answers");
    assert!(Instant::now() >= deadline, "given up at the deadline, not before");
    asked.set(0);
    assert!(!tunnel_answers_by(far(), ask(u32::MAX), || true), "the run failed");
    assert_eq!(asked.get(), 1, "stopped at once, long before the deadline");
}

/// **Only a raised tunnel's own port is waited on**: both tunnels recorded, the cloud one raised on its port and the ssh
/// raise refused (one run at a time), so a `hub_proxy` naming the ssh mouth is not waited for (nothing will answer there,
/// and the start would sit out the whole deadline); the cloud's port is; a proxy off loopback never is.
#[test]
fn only_a_hub_proxy_a_raised_tunnel_listens_on_is_waited_for() {
    let local = |port| Some(std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port)));
    let cloud_only = [17877];
    assert_eq!(proxy_to_wait_for(local(7877), &cloud_only), None, "the refused ssh mouth");
    assert_eq!(proxy_to_wait_for(local(17877), &cloud_only), local(17877));
    assert_eq!(proxy_to_wait_for(local(7877), &[]), None, "nothing raised");
    let remote = Some(std::net::SocketAddr::from(([10, 0, 0, 1], 17877)));
    assert_eq!(proxy_to_wait_for(remote, &cloud_only), None, "off loopback");
    assert_eq!(proxy_to_wait_for(None, &cloud_only), None);
}

/// **The Server group's words follow the records without reading them each frame**: the answer is kept while the
/// proxy and the two records' modification times stand, and a record a connect writes (a new time) is read at the
/// next frame, the server port it recorded with it.
#[test]
fn the_hub_proxy_caption_follows_a_record_a_connect_writes() {
    let dir = tempfile::tempdir().expect("a settings directory");
    let proxy = std::net::SocketAddr::from(([127, 0, 0, 1], 17877));
    let unrecorded = "local port 17877, no tunnel recorded on it";
    assert_eq!(hub_proxy_caption(dir.path(), proxy), unrecorded);
    assert_eq!(hub_proxy_caption(dir.path(), proxy), unrecorded, "the kept answer");
    let state = dir.path().join(vike_paths::state_path::STATE_SUBDIR);
    let words = Words { say: &|_| {}, warn: &|_| {}, inherit: false };
    vike_client::attach::record_tunnel(
        Some(&state),
        "app@box",
        17879,
        17877,
        Some(2222),
        0,
        &words,
    );
    let ssh = "connected over ssh (server port 2222), local port 17877";
    assert_eq!(hub_proxy_caption(dir.path(), proxy), ssh);
    let other = std::net::SocketAddr::from(([127, 0, 0, 1], 17878));
    assert_eq!(hub_proxy_caption(dir.path(), other), "local port 17878, no tunnel recorded on it");
}

/// A run that connected asks for ONE reconnect when it ends, to the address IT stored (here a tunnel
/// mouth on another port than 7879), never an assumed one; a failed run and a tunnel run ask none, and
/// a line of an older run lands nowhere.
#[test]
fn a_connected_run_reconnects_once_to_the_address_it_stored() {
    let dial = || Some("127.0.0.1:17879".to_string());
    with_run(|r| *r = Some(BackendLinkRun { generation: 7, ..BackendLinkRun::default() }));
    assert_eq!(take_reconnect(), None, "still running");
    finish(6, Some("old".into()), true, dial());
    assert_eq!(current().unwrap().ok, None, "another run's end changes nothing");
    finish(7, None, true, dial());
    assert_eq!(current().unwrap().ok, Some(true));
    assert_eq!(take_reconnect(), dial());
    assert_eq!(take_reconnect(), None, "once");
    with_run(|r| *r = Some(BackendLinkRun { generation: 8, ..BackendLinkRun::default() }));
    finish(8, Some("exit 3".into()), false, None);
    let run = current().unwrap();
    assert_eq!((run.ok, run.lines), (Some(false), vec!["exit 3".to_string()]));
    assert_eq!(take_reconnect(), None, "a failed run stored no address");
    with_run(|r| *r = Some(BackendLinkRun { generation: 9, ..BackendLinkRun::default() }));
    finish(9, None, true, None);
    assert_eq!(take_reconnect(), None, "a tunnel run takes no keys");
}

/// **A connect's datahub row is the running desktop's datahub address at once, with no restart.** `main` reads
/// `config.datahub_addr` once, at start, and a cloud connect has no tradehub whose advertisement would carry the new
/// address the way an ssh connect's reconnect does: before any connect the explicit rung is the row read at start;
/// once a connect has filed the row, it is the filed address, which the adoption rule dials over any advertisement.
#[test]
fn a_connects_datahub_row_is_the_running_desktops_datahub_address() {
    let dir = tempfile::tempdir().expect("a settings directory");
    vike_secrets::create_store(dir.path().to_str()).expect("an empty store");
    let state = dir.path().join(vike_paths::state_path::STATE_SUBDIR);
    let process = ChangeProcess::new("vike-test", 4711, "0.1.0");
    let words = Words { say: &|_| {}, warn: &|_| {}, inherit: false };
    let at_start = Some("<host>:7878");
    assert_eq!(datahub_dial_row(at_start).as_deref(), at_start, "nothing filed yet");

    let rows = vike_client::attach::cloud_tunnel::dial_rows(17877);
    let rows = rows.iter().map(|(key, value)| (*key, value.as_str()));
    write_dial_rows(dir.path(), &state, &process, 1, rows, &words).expect("the cloud's rows");
    let filed = format!("localhost:{}", vike_config::config::DEFAULT_DATAHUB_PORT);
    assert_eq!(datahub_dial_row(at_start), Some(filed.clone()), "the row a connect filed");
    let dialled = crate::data::datahub::resolve_datahub_address(
        datahub_dial_row(None).as_deref(),
        Some("<host>:7878"),
    );
    assert_eq!(dialled, Some(filed), "an explicit row outranks an advertisement");
}

/// **A connect's `config.hub_proxy` row is the running desktop's proxy at once, with no restart** (decision 0342):
/// once a connect has filed it, it outranks the row `main` read at start, and every hub dial pairs it with its hub.
#[test]
fn a_connects_hub_proxy_row_is_the_running_desktops_proxy() {
    let dir = tempfile::tempdir().expect("a settings directory");
    vike_secrets::create_store(dir.path().to_str()).expect("an empty store");
    let state = dir.path().join(vike_paths::state_path::STATE_SUBDIR);
    let process = ChangeProcess::new("vike-test", 4711, "0.1.0");
    let words = Words { say: &|_| {}, warn: &|_| {}, inherit: false };
    let rows = [(HUB_PROXY_KEY, "127.0.0.1:17880")];
    write_dial_rows(dir.path(), &state, &process, 1, rows, &words).expect("the proxy's row");
    let filed: std::net::SocketAddr = "127.0.0.1:17880".parse().unwrap();
    let at_start = Some("127.0.0.1:17879".parse().unwrap());
    assert_eq!(
        hub_proxy_row(at_start),
        Some(filed),
        "the row a connect filed outranks the start's"
    );
    let dial = vike_client::resolved::hub_dial("localhost:17879", hub_proxy_row(None));
    assert_eq!(dial.proxy, Some(filed), "a hub dial goes through it");

    // A disconnect takes it back at once, the start's row included, and a second one finds nothing to take.
    clear_hub_proxy(dir.path(), &state, &process, 2, &words).expect("the row removed");
    assert_eq!(hub_proxy_row(at_start), None, "every hub is dialled directly again");
    clear_hub_proxy(dir.path(), &state, &process, 3, &words).expect("no row is nothing to do");
}

/// The start-up cloud tunnel raises only what a connect recorded: with no record it raises nothing and makes nothing,
/// neither a store nor a state folder.
#[test]
fn the_start_up_cloud_tunnel_with_no_record_raises_and_makes_nothing() {
    let dir = tempfile::tempdir().expect("a settings directory");
    let words = Words { say: &|_| {}, warn: &|_| {}, inherit: false };
    assert_eq!(cloud_tunnel_to_raise_in(dir.path()), None);
    let link = BackendLink::Cloud("https://door.example.org".to_string());
    assert!(matches!(connect_now(&link, dir.path(), None, &words), Ok(None)));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "no store, no state");
}
