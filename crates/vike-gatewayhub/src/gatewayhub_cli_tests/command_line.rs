//! The command line: `--help`, `--version`, refused flags, the bind guard, the boot and the wire hook's hand-over.

use super::*;

/// `--help` and `-h`: exit 0, usage on STDOUT, and the settings page names the row and its default —
/// the default read off the constant, so the help cannot drift from the thing it describes.
#[test]
fn help_is_a_success_on_stdout_and_names_the_row_and_its_default() {
    for flag in ["--help", "-h"] {
        let exit = read_args(argv(&[flag])).expect_err("help ends the parse");
        assert_eq!((exit.code, exit.to_stdout), (0, true), "{flag}");
        assert!(exit.text.contains("Usage:"), "{flag}: {}", exit.text);
        assert!(exit.text.contains("config.gatewayhub_addr"), "{flag}: {}", exit.text);
        assert!(
            exit.text.contains(DEFAULT_GATEWAYHUB_ADDRESS),
            "{flag}: the help states the compiled default {DEFAULT_GATEWAYHUB_ADDRESS}"
        );
        assert!(exit.text.contains("NON-LOOPBACK"), "{flag}: the bind rule is on the page");
    }
}

/// `--version`/`-V`: the build identity line on stdout, exit 0.
#[test]
fn version_prints_the_build_identity_on_stdout() {
    for flag in ["--version", "-V"] {
        let exit = read_args(argv(&[flag])).expect_err("version ends the parse");
        assert_eq!((exit.code, exit.to_stdout), (0, true), "{flag}");
        assert!(
            exit.text.contains(env!("CARGO_PKG_NAME"))
                && exit.text.contains(env!("CARGO_PKG_VERSION")),
            "{flag}: {}",
            exit.text
        );
    }
}

/// The daemon takes NO flags, and what it is given beyond that is refused rather than ignored: a
/// typo in a unit's `ExecStart=` used to start the server as if nothing were wrong.
#[test]
fn an_unknown_flag_or_a_stray_positional_is_refused() {
    assert!(read_args(Vec::new()).is_ok(), "a plain start parses");
    let cases: [&[&str]; 3] =
        [&["--adr=127.0.0.1:7883"], &["--addr", "127.0.0.1:7883"], &["serve"]];
    for bad in cases {
        let exit = read_args(argv(bad)).expect_err("refused");
        assert_eq!((exit.code, exit.to_stdout), (2, false), "{bad:?}");
        assert!(exit.text.contains("vike-gatewayhub:"), "{bad:?}: {}", exit.text);
        assert!(exit.text.contains("Usage:"), "{bad:?}: {}", exit.text);
    }
}

// -- the bind guard -----------------------------------------------------------------------------

/// Loopback addresses are accepted, in both families.
#[test]
fn a_loopback_address_is_accepted() {
    for ok in ["127.0.0.1:7883", "127.0.0.1:0", "[::1]:7883", "127.1.2.3:7883"] {
        let targets = resolve_loopback(ok).unwrap_or_else(|e| panic!("{ok}: {e:?}"));
        assert!(!targets.is_empty() && targets.iter().all(|a| a.ip().is_loopback()), "{ok}");
    }
    assert!(
        resolve_loopback(DEFAULT_GATEWAYHUB_ADDRESS).is_ok(),
        "the compiled default is loopback"
    );
}

/// Anything reachable off-box is refused naming the offending address: a wildcard bind, a LAN
/// address, a public one. There is no argument that could lift it.
#[test]
fn a_non_loopback_address_is_refused_outright() {
    for bad in ["0.0.0.0:7883", "[::]:7883", "<host>:7883", "<host>:7883", "8.8.8.8:7883"] {
        match resolve_loopback(bad) {
            Err(BindRefusal::NotLoopback(exposed)) => {
                assert_eq!(exposed.port(), 7883, "{bad}");
                assert!(!exposed.ip().is_loopback(), "{bad}");
            }
            other => panic!("{bad}: expected a non-loopback refusal, got {other:?}"),
        }
    }
}

/// An address that resolves to nothing is its OWN refusal — a typo is not "exposed" — and is still
/// a refusal: `bind` could not have succeeded either way. It carries the resolver's reason, naming
/// the address, so the boot's log line says WHY.
#[test]
fn an_address_that_resolves_to_nothing_is_refused_apart() {
    for bad in ["127.0.0.1:notaport", "127.0.0.1:99999", "127.0.0.1", ""] {
        match resolve_loopback(bad) {
            Err(BindRefusal::Unresolvable(why)) => {
                assert!(why.contains(&format!("`{bad}` does not resolve")), "{bad:?}: {why}");
            }
            other => panic!("{bad:?}: expected an unresolvable refusal, got {other:?}"),
        }
    }
}

// -- the run order, in process ------------------------------------------------------------------

/// With no row at all the wire is handed the compiled default on loopback, every earlier phase
/// done: the stop signal armed but not raised, a venue-settings read with no `venue_setting` row
/// (each venue carries the release's addresses, decision 0265), an empty shadow ledger.
#[test]
fn the_wire_is_handed_everything_the_earlier_phases_made() {
    let dir = planted(&[]);
    let called = Cell::new(0);
    let exit = run_with(&vars_for(dir.path()), None, &[], |ready| {
        called.set(called.get() + 1);
        assert_eq!(ready.bind.len(), 1);
        assert_eq!(ready.bind[0].to_string(), DEFAULT_GATEWAYHUB_ADDRESS);
        assert!(!ready.stop.is_requested(), "armed, not raised");
        assert!(ready.venue_settings.values().all(|s| s.rows().next().is_none()), "no setting row");
        assert_eq!(
            ready.venue_settings.get("binance").map(|s| s.urls()),
            Some(&vike_venues::venue_urls::VenueUrls::seed("binance")),
            "the addresses are the release's"
        );
        let snap = ready.budget.snapshot(std::time::Instant::now());
        assert!(snap.lines.is_empty() && snap.unmetered == 0, "an empty ledger: {snap:?}");
        assert!(
            ready
                .booted
                .settings_dir
                .as_deref()
                .is_some_and(|d| d.ends_with(dir.path().file_name().expect("a name"))),
            "the boot walked to the project the vars named"
        );
        ExitCode::from(7)
    });
    assert_eq!(called.get(), 1, "the wire runs exactly once");
    assert_eq!(code(exit), code(ExitCode::from(7)), "and its status is the process's");
}

/// The row decides the bind: `config.gatewayhub_addr` beats the compiled default.
#[test]
fn the_row_decides_the_bind() {
    let dir = planted(&[("config", "gatewayhub_addr", "\"127.0.0.1:7999\"")]);
    let seen = Cell::new(String::new());
    let _ = run_with(&vars_for(dir.path()), None, &[], |ready| {
        seen.set(ready.bind[0].to_string());
        ExitCode::SUCCESS
    });
    assert_eq!(seen.into_inner(), "127.0.0.1:7999");
}

/// A non-loopback row exits 78 (a refused configuration, parked rather than restarted) and the wire is
/// NEVER called: nothing is bound, nothing dialled.
#[test]
fn a_non_loopback_row_exits_operator_needed_before_the_wire() {
    for bad in ["0.0.0.0:7883", "<host>:7883"] {
        let dir = planted(&[("config", "gatewayhub_addr", &format!("\"{bad}\""))]);
        let called = Cell::new(false);
        let exit = run_with(&vars_for(dir.path()), None, &[], |_| {
            called.set(true);
            ExitCode::SUCCESS
        });
        assert_eq!(
            code(exit),
            code(ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT)),
            "{bad}"
        );
        assert!(!called.get(), "{bad}: the wire must not run behind a refused bind");
    }
}

/// A refused BOOT (a retired variable, here `VIKE_DATAHUB_ADDR`, decision 0111) exits 78 too, and the
/// wire is never called: a restart would meet the same variable.
#[test]
fn a_refused_boot_exits_operator_needed_before_the_wire() {
    let dir = planted(&[]);
    let mut vars = vars_for(dir.path());
    vars.insert("VIKE_DATAHUB_ADDR".to_string(), "127.0.0.1:1".to_string());
    let called = Cell::new(false);
    let exit = run_with(&vars, None, &[], |_| {
        called.set(true);
        ExitCode::SUCCESS
    });
    assert_eq!(code(exit), code(ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT)));
    assert!(!called.get(), "the wire must not run behind a refused boot");
}

/// The ONE read of the `venue_setting` table is handed on whole to the venue clients, and an
/// unreadable store degrades to every venue's built-in defaults rather than failing the boot. A
/// build that links the bridge also hands the same read to the egress declaration, in every shape.
#[test]
fn the_venue_settings_read_is_handed_on_whole() {
    let rows = [VenueSettingRow {
        venue: "polymarket".to_string(),
        tier: None,
        field: "PROXY_HOST".to_string(),
        value: "127.0.0.1".to_string(),
    }];
    let all =
        BTreeMap::from([("polymarket".to_string(), VenueSettings::from_rows("polymarket", &rows))]);
    let readable = Ok(all.clone());
    let kept = venue_settings_of(Some(&readable));
    assert_eq!(kept, all, "a readable table is handed on whole");
    assert_eq!(
        kept.get("polymarket")
            .and_then(|v| v.get(SettingTier::Any, &vike_venues::venue_fields::PROXY_HOST)),
        Some("127.0.0.1")
    );
    let seeded = vike_secrets::venue_setting::seeded_venue_settings();
    assert_eq!(
        venue_settings_of(None),
        seeded,
        "no settings directory: no rows, the seed's addresses"
    );
    assert!(seeded.values().all(|v| v.rows().next().is_none()), "no setting row at all");

    let unreadable = Err(vike_secrets::StoreError {
        path: std::path::PathBuf::from("vike.db"),
        kind: vike_secrets::StoreErrorKind::VanishedDatabase,
    });
    assert_eq!(
        venue_settings_of(Some(&unreadable)),
        seeded,
        "an unreadable store reads as no rows and the seed's addresses"
    );

    // The declaration takes the same read in every shape (a build that links the bridge only). The
    // bridge keeps ONE process-wide egress, so these three shapes all declare the built-in default:
    // a declaration that differed from an earlier one would only be logged, but a lib test binary
    // is one process and must not leave a custom proxy behind for the next test.
    #[cfg(feature = "data")]
    {
        let none_stored: Result<BTreeMap<String, VenueSettings>, vike_secrets::StoreError> =
            Ok(BTreeMap::new());
        declare_polymarket_egress(Some(none_stored));
        declare_polymarket_egress(Some(unreadable));
        declare_polymarket_egress(None);
    }
    drop(readable);
}

/// The real wire refuses to look like a running gateway: over a clean project it exits and the log
/// says WHY, in the build's own words. With the venue bridges (`data`) the reason is the hub keys,
/// which a clean project does not hold (always keyed: no keys, no start, and no socket was opened),
/// and the exit is 78, setup needed, which a supervisor parks (decision 0260); without them the reason
/// is that the build has no venue lane at all, exit 2. Either way a unit that waits for this process
/// sees it fail instead of a gateway that answers nothing.
#[test]
fn the_default_wire_refuses_to_look_like_a_running_gateway() {
    let dir = planted(&[]);
    let (exit, events) = vike_log::capture::captured(|| run(&vars_for(dir.path()), None, &[]));
    let want: u8 = if cfg!(feature = "data") { vike_utility::cli::OPERATOR_NEEDED_EXIT } else { 2 };
    assert_eq!(code(exit), code(ExitCode::from(want)));
    let errors: Vec<&str> = events
        .iter()
        .filter(|e| e.level == tracing::Level::ERROR)
        .map(|e| e.message.as_str())
        .collect();
    let why = if cfg!(feature = "data") {
        "setup needed: run `vike-trader gatewayhub setup`"
    } else {
        "built without the `data` feature: no venue lane"
    };
    assert!(errors.iter().any(|m| m.contains(why)), "the refusal says why ({why}): {errors:?}");
    assert!(
        !events.iter().any(|e| e.target.contains("server::accept")),
        "the server must not have been entered behind a refusal: {events:?}"
    );
}
