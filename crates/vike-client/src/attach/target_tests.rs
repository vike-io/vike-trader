use super::*;

/// The line `vikectl` prints reads back into a host and a folder; anything ssh could read as an
/// option, or a folder `vike-trader` would refuse, is refused here first.
#[test]
fn an_address_line_reads_into_a_host_and_a_folder() {
    let line = parse_server_line("  app@203.0.113.7:/home/app/vike/ \n").unwrap();
    assert_eq!(
        line,
        BackendLinkAddress { host: "app@203.0.113.7".into(), project: "/home/app/vike".into() }
    );
    for bad in [
        "",
        "app@host",
        ":/srv/vike",
        "-oProxyCommand=x:/srv/vike",
        "app@host:relative/vike",
        "app@host:/srv/a b",
        "app@host:/srv/$(id)",
        "a b@host:/srv/vike",
    ] {
        assert!(parse_server_line(bad).is_err(), "{bad:?}");
    }
}

/// A connect's target is the address line, or a bare ssh host for the key this box holds; a host ssh would
/// read as an option is refused, and so is anything with a `:` that is not an address line.
#[test]
fn a_target_is_an_address_line_or_a_bare_host() {
    assert_eq!(
        parse_target(" app@box:/srv/vike "),
        Ok(ConnectTarget::Server(BackendLinkAddress {
            host: "app@box".into(),
            project: "/srv/vike".into()
        }))
    );
    assert_eq!(parse_target("my-node"), Ok(ConnectTarget::Host("my-node".into())));
    assert_eq!(parse_target("app@box"), Ok(ConnectTarget::Host("app@box".into())));
    for bad in ["", "-oProxyCommand=x", "a b", "app@box:7879"] {
        assert!(parse_target(bad).is_err(), "{bad:?}");
    }
}

/// **A web address is the cloud's door to `parse_target`, and refused by the address-line reader**: it would
/// otherwise split into a host `https` and a folder `//…`, and ssh would be started against a host called `https`.
/// Plain http off loopback is no door's address (row 11.3).
#[test]
fn a_web_address_is_the_clouds_door_and_no_address_line() {
    let refusal = RefusalClientConnect::CloudNotAnAddressLine.rendered();
    assert!(refusal.starts_with("error [connect.cloud.not_an_address_line]: "), "{refusal}");
    for (url, door) in [
        ("https://example.com", "https://example.com"),
        ("  https://example.com/  ", "https://example.com"),
        ("http://127.0.0.1:7884", "http://127.0.0.1:7884"),
    ] {
        assert_eq!(parse_target(url), Ok(ConnectTarget::Cloud(door.to_string())), "{url:?}");
        assert_eq!(parse_server_line(url), Err(refusal.clone()), "{url:?}");
    }
    for plain in ["http://203.0.113.9:7879", "https://example.com/v1/x"] {
        let refused = parse_target(plain).expect_err(plain);
        assert!(refused.starts_with("error [connect.cloud.not_a_door]: "), "{refused}");
    }
}
