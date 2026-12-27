use super::*;

fn parsed(argv: &[&str]) -> Result<(Option<ConnectTarget>, Option<u16>), String> {
    parse(argv.iter().map(|s| (*s).to_string())).map_err(|stop| stop.to_string())
}

/// The three targets: the address line the server printed, a bare ssh host, and a guest's invitation (no target).
#[test]
fn a_target_is_the_address_line_a_bare_host_or_an_invitation() {
    let Ok((Some(ConnectTarget::Server(line)), None)) = parsed(&["app@box:/srv/vike/"]) else {
        panic!("{:?}", parsed(&["app@box:/srv/vike/"]));
    };
    assert_eq!((line.host.as_str(), line.project.as_str()), ("app@box", "/srv/vike"));
    assert_eq!(
        parsed(&["my-node", "--port", "9301"]),
        Ok((Some(ConnectTarget::Host("my-node".into())), Some(9301)))
    );
    assert_eq!(parsed(&["--invitation"]), Ok((None, None)));
}

/// **A web address is the research cloud's door** (row 11.3), and one that is no door's is refused with its typed id
/// on the usage rung, by the parse: plain http off loopback, or a door with an ssh tunnel's `--port`.
#[test]
fn a_web_address_is_the_clouds_door_and_one_that_is_none_is_refused_before_anything_runs() {
    assert_eq!(
        parsed(&["https://door.example.org/"]),
        Ok((Some(ConnectTarget::Cloud("https://door.example.org".into())), None))
    );
    let refused = parsed(&["http://door.example.org"]).expect_err("plain http off loopback");
    assert!(refused.contains("error [connect.cloud.not_a_door]: "), "{refused}");
    let refused = parsed(&["https://door.example.org", "--port", "9301"]).expect_err("a port");
    assert!(refused.contains("--port"), "{refused}");
}

/// Every other refusal of the line names what is wrong: no target, a target beside --invitation, a second
/// argument, a port that is no TCP port, a host ssh would read as an option.
#[test]
fn a_wrong_line_is_refused_by_name() {
    let refused = |argv: &[&str], needle: &str| {
        let why = parsed(argv).expect_err("refused");
        assert!(why.contains(needle), "{argv:?}: {why}");
    };
    refused(&[], "needs a TARGET");
    refused(&["--invitation", "app@box:/srv/vike"], "no TARGET with it");
    // The stray word is never echoed (it could be a pasted secret): `args::parse` hides it.
    refused(&["app@box:/srv/vike", "deadbeef"], "unexpected argument '<hidden>'");
    refused(&["my-node", "--port", "0"], "--port takes a TCP port");
    refused(&["--", "-oProxyCommand=x"], "not an ssh host");
    refused(&["app@box:relative"], "absolute path");
}
