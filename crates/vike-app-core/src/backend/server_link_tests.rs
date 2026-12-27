use super::*;

/// **The Server line takes what `vike-trader connect` takes, read by its parser**: the address line registers this PC
/// there, a bare ssh host raises the tunnel for the key it holds, and a web address is refused with the CLI's typed
/// id (it would otherwise read as a host called `https`).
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
    let refused = link_of_line("https://example.com").err().expect("a web address is refused");
    assert!(refused.starts_with("error [connect.cloud.not_yet]: "), "{refused}");
    for bad in ["", "-oProxyCommand=x:/srv/vike", "app@host:relative/vike"] {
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

/// The start-up tunnel is raised only when one was recorded, the desktop dials its mouth and nothing
/// answers there.
#[test]
fn a_recorded_tunnel_is_raised_only_when_its_silent_mouth_is_dialled() {
    let rec = || Some(("app@box".to_string(), 17879));
    assert_eq!(tunnel_to_raise(rec(), "127.0.0.1:17879", |_| false), Some("app@box".into()));
    assert_eq!(tunnel_to_raise(rec(), "127.0.0.1:17879", |_| true), None, "already up");
    assert_eq!(tunnel_to_raise(rec(), "<host>:7879", |_| false), None, "another backend");
    assert_eq!(tunnel_to_raise(None, "127.0.0.1:17879", |_| false), None, "no record");
    assert_eq!(tunnel_to_raise(Some((String::new(), 17879)), "127.0.0.1:17879", |_| false), None);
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
