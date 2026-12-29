use super::*;
use vike_hub_protocol::access::DeviceKey;

fn line(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_string()).collect()
}

/// The four plain settings are ARGUMENTS (decision 0111): defaults when absent, both spellings of a
/// value accepted, and every malformed line refused by name rather than defaulted in silence.
#[test]
fn the_command_line_carries_the_four_settings_and_refuses_a_malformed_one() {
    let Ok(none) = read_args(&[]) else { panic!("an empty line is a run") };
    assert_eq!(
        none,
        BuilderArgs {
            port: DEFAULT_PORT,
            out_dir: PathBuf::from(DEFAULT_OUT_DIR),
            retain: DEFAULT_RETAIN,
            workspace_root: None,
            sdk_root: None,
            jail_probe: false,
            prebuild_mounts: None,
        }
    );
    let Ok(all) = read_args(&line(&[
        "--port",
        "0",
        "--out-dir=/srv/p",
        "--retain",
        "9",
        "--workspace-root",
        "/src/tree",
    ])) else {
        panic!("a full line is a run")
    };
    assert_eq!(
        all,
        BuilderArgs {
            port: 0,
            out_dir: PathBuf::from("/srv/p"),
            retain: 9,
            workspace_root: Some(PathBuf::from("/src/tree")),
            sdk_root: None,
            jail_probe: false,
            prebuild_mounts: None,
        }
    );
    let help = read_args(&line(&["--help"])).expect_err("--help is answered, not run");
    assert_eq!((help.code, help.to_stdout), (0, true), "{help:?}");
    assert!(help.text.contains("Usage:") && help.text.contains("--workspace-root"), "{help:?}");
    let version = read_args(&line(&["-V"])).expect_err("--version is answered, not run");
    assert_eq!((version.code, version.to_stdout), (0, true), "{version:?}");
    for (bad, says) in [
        (&["--port", "x"][..], "--port: not a port number: x"),
        (&["--port", "65536"][..], "--port: not a port number: 65536"),
        (&["--retain", "-1"][..], "--retain: not a count: -1"),
        (&["--out-dir"][..], "--out-dir"),
        (&["--out-dir", "--port", "0"][..], "--out-dir"),
        (&["--workspace-root="][..], "needs a non-empty value"),
        (&["--workspace-root", "  "][..], "needs a non-empty value"),
        (&["--port="][..], "needs a non-empty value"),
        (&["--prot", "1"][..], "--prot"),
        (&["--port", "1", "--port", "2"][..], "--port"),
        (&["stray"][..], "unexpected argument"),
    ] {
        let err = read_args(&line(bad)).expect_err("a malformed line must be refused");
        assert_eq!(err.code, 2, "{bad:?}: a usage error exits 2: {err:?}");
        assert!(!err.to_stdout, "{bad:?}: a usage error is stderr: {err:?}");
        assert!(err.text.contains(says), "{bad:?}: {}", err.text);
    }
}

/// Every command line the builder ACCEPTS today, pinned as POSITIVE cases (decision 0155:
/// "everything an operator could WRITE and have accepted before stays accepted"). The case table
/// is the pin; only `seen` adapts when the reader changes. `None` there is a REFUSED line, and
/// `Err(true)` is `-h`/`--help`.
#[test]
fn every_accepted_command_line_stays_accepted() {
    let seen = |args: &[&str]| -> Option<Result<BuilderArgs, bool>> {
        match read_args(&line(args)) {
            Ok(a) => Some(Ok(a)),
            // `-h`/`--help` are answered by the reader (exit 0, stdout), not run.
            Err(exit) if exit.code == 0 => Some(Err(true)),
            Err(_) => None,
        }
    };
    let run = |port: u16, out: &str, retain: usize, root: Option<&str>| {
        Some(Ok(BuilderArgs {
            port,
            out_dir: PathBuf::from(out),
            retain,
            workspace_root: root.map(PathBuf::from),
            sdk_root: None,
            jail_probe: false,
            prebuild_mounts: None,
        }))
    };
    let cases = [
        // deploy/vike-strategy-builder.service.
        (
            "the shipped unit",
            vec![
                "--port",
                "7881",
                "--out-dir",
                "/srv/vike-<unit>/user_data/strategy-builds",
                "--retain",
                "5",
                "--workspace-root",
                "/checkout/vike-trader-rust",
            ],
            run(
                7881,
                "/srv/vike-<unit>/user_data/strategy-builds",
                5,
                Some("/checkout/vike-trader-rust"),
            ),
        ),
        // tests/refusal_reaches_stderr.rs and tests/child_env.rs: a free port, in a scratch dir.
        (
            "the smoke tests",
            vec!["--workspace-root", "/w", "--port", "0", "--out-dir", "/o"],
            run(0, "/o", DEFAULT_RETAIN, Some("/w")),
        ),
        ("no flags", vec![], run(DEFAULT_PORT, DEFAULT_OUT_DIR, DEFAULT_RETAIN, None)),
        (
            "the root alone",
            vec!["--workspace-root", "/src/tree"],
            run(DEFAULT_PORT, DEFAULT_OUT_DIR, DEFAULT_RETAIN, Some("/src/tree")),
        ),
        (
            "every flag inline",
            vec!["--port=9", "--out-dir=/srv/p", "--retain=3", "--workspace-root=/r"],
            run(9, "/srv/p", 3, Some("/r")),
        ),
        (
            "flags in any order",
            vec!["--retain", "1", "--workspace-root", "/r", "--port", "2"],
            run(2, DEFAULT_OUT_DIR, 1, Some("/r")),
        ),
        (
            "a padded number and root",
            vec!["--port", " 7881 ", "--retain", " 4", "--workspace-root", " /r "],
            run(7881, DEFAULT_OUT_DIR, 4, Some("/r")),
        ),
        ("a zero retention", vec!["--retain", "0"], run(DEFAULT_PORT, DEFAULT_OUT_DIR, 0, None)),
        // The deployed unit since decision 0296: the installed SDKs.
        (
            "the installed SDKs",
            vec!["--sdk-root", "/srv/p/vendor/vike-strategy-source", "--retain=2000"],
            Some(Ok(BuilderArgs {
                sdk_root: Some(PathBuf::from("/srv/p/vendor/vike-strategy-source")),
                ..read_args(&line(&["--retain", "2000"])).expect("a run")
            })),
        ),
        // The deploy's prebuild (`crate::prebuild`): the strategies folder it reads the mounted files from.
        (
            "the deploy's prebuild",
            vec![
                "--sdk-root",
                "/srv/p/vendor/vike-strategy-source",
                "--prebuild-mounts",
                "/srv/p/strategies",
            ],
            Some(Ok(BuilderArgs {
                sdk_root: Some(PathBuf::from("/srv/p/vendor/vike-strategy-source")),
                prebuild_mounts: Some(PathBuf::from("/srv/p/strategies")),
                ..read_args(&line(&[])).expect("a run")
            })),
        ),
        ("-h", vec!["-h"], Some(Err(true))),
        ("--help", vec!["--help"], Some(Err(true))),
        ("help after a flag", vec!["--port", "1", "--help"], Some(Err(true))),
    ];
    for (what, args, want) in cases {
        assert_eq!(seen(&args), want, "{what}: {args:?}");
    }
}

/// A leftover retired variable refuses the service's boot, naming the argument that replaced it —
/// never its value (`vike_config::REMOVED_ENV` carries the four). Names composed so the registry's
/// literal sweep reads no fixture here.
#[test]
fn a_retired_variable_refuses_the_boot_naming_its_argument() {
    let settings = tempfile::tempdir().expect("a settings directory");
    let located = HashMap::from([(
        concat!("VIKE", "_SETTINGS_DIR").to_string(),
        settings.path().display().to_string(),
    )]);
    let booted = boot(&located, None).expect("a clean environment boots");
    assert_eq!(booted.settings_dir.as_deref(), Some(settings.path()), "the boot's one answer");
    let root = concat!("VIKE", "_STRATEGY_BUILDER_WORKSPACE_ROOT");
    let mut set = located.clone();
    set.insert(root.to_string(), "/secret/tree".to_string());
    let why = boot(&set, None).err().expect("a set variable refuses");
    assert!(why.contains(root) && why.contains("--workspace-root"), "{why}");
    assert!(!why.contains("/secret/tree"), "never the value: {why}");
}

/// `BuildOk` names the sha, the SDK and the build folder (`PROTO_VERSION` 4, decision 0296), the two
/// read off the artifact's path: a numbered SDK's number, `None` for SDK dev, nothing for another shape; and the
/// CPU its caller is chargeable for (`PROTO_VERSION` 8).
#[test]
fn build_ok_names_the_sha_the_sdk_and_the_folder() {
    let sha = "ab".repeat(32);
    let at = |sdk: &str| PathBuf::from("/b").join(sdk).join("0123abcd").join(format!("{sha}.so"));
    assert_eq!(sdk_and_folder(&at("sdk-3")), Some((Some(3), "0123abcd".to_string())));
    assert_eq!(sdk_and_folder(&at("sdk-dev")), Some((None, "0123abcd".to_string())));
    assert_eq!(sdk_and_folder(&at("0123abcd")), None, "the layout before SDKs");
    assert_eq!(PROTO_VERSION, 9);
    let folder = "0123abcd".to_string();
    let ok =
        Response::BuildOk { sha: sha.clone(), sdk: Some(3), folder: folder.clone(), cpu_ms: 2_100 };
    assert_eq!(
        serde_json::to_value(&ok).expect("serialize"),
        serde_json::json!({ "BuildOk": { "sha": sha, "sdk": 3, "folder": "0123abcd", "cpu_ms": 2_100 } })
    );
    let dev = Response::BuildOk { sha: sha.clone(), sdk: None, folder, cpu_ms: 0 };
    let text = serde_json::to_string(&dev).expect("serialize");
    assert!(text.contains(r#""sdk":null"#), "SDK dev is said, never left out: {text}");
}

/// The tradehub's live ask.
fn live() -> Asker {
    Asker { caller: Caller::Tradehub, priority: Priority::Live }
}

/// The backtesthub's ask for the box's one person.
fn research() -> Asker {
    Asker { caller: Caller::Backtesthub { user: LOCAL_USER_ID.into() }, priority: Priority::Owner }
}

/// A frame through positional msgpack and back: its `Debug` after the trip, and its bytes.
fn msgpack<T: Serialize + serde::de::DeserializeOwned + fmt::Debug>(
    frame: &T,
) -> (String, Vec<u8>) {
    let mut wire = Vec::new();
    write_message(&mut wire, frame).expect("encode");
    let back: T = read_message(&mut wire.as_slice()).expect("decode");
    (format!("{back:?}"), wire)
}

/// Every frame past the handshake round-trips as POSITIONAL msgpack (`write_message`: no field names on
/// the wire), each value back as sent, the [`Asker`] of `PROTO_VERSION` 6 included. The handshake's frames
/// are the hubs' own (`vike_hub_protocol::handshake`, pinned there).
#[test]
fn every_frame_round_trips_in_its_codec() {
    let text =
        "//! ```toml\n//! [strategy]\n//! sdk = 3\n//! ```\npub fn events<B>() {} // ünïcode\n";
    let user =
        Asker { caller: Caller::Backtesthub { user: "u-42".into() }, priority: Priority::User };
    let requests = [
        Request::Build {
            asker: live(),
            path: "trend/a.rs".into(),
            text: text.into(),
            sdk: Some(7),
            toolchain_fp: "fp".into(),
        },
        Request::Build {
            asker: user,
            path: "trend/b.rs".into(),
            text: String::new(),
            sdk: None,
            toolchain_fp: String::new(),
        },
        Request::BuildStudy {
            asker: research(),
            name: "poly_mm".into(),
            files: vec![("poly_mm.rs".into(), text.into()), ("matrix.rs".into(), String::new())],
            toolchain_fp: String::new(),
        },
        Request::Status,
    ];
    for request in &requests {
        assert_eq!(msgpack(request).0, format!("{request:?}"));
    }
    let sha = "ab".repeat(32);
    let responses = [
        Response::BuildOk {
            sha: sha.clone(),
            sdk: Some(3),
            folder: "0123abcd".into(),
            cpu_ms: 2_100,
        },
        Response::BuildOk { sha: sha.clone(), sdk: None, folder: "0123abcd".into(), cpu_ms: 0 },
        Response::BuildErr(
            render::RefusalBuilderBuild::Compile {
                diagnostics: "error[E0425]: cannot find value `x`\n".into(),
            }
            .into(),
        ),
    ];
    for response in &responses {
        assert_eq!(msgpack(response).0, format!("{response:?}"));
    }
    // The refusal frame: the builder's id beside its bare words, positional (`PROTO_VERSION` 5), the id as its catalog
    // NUMBER (`PROTO_VERSION` 9: `vike_hub_protocol::catalog_id`), never its word.
    let Response::BuildErr(refusal) = &responses[2] else { panic!("the BuildErr") };
    assert_eq!(refusal.id, "strategy.build.compile_failed");
    assert_eq!(refusal.text, "compile failed:\nerror[E0425]: cannot find value `x`\n");
    let (_, wire) = msgpack(&responses[2]);
    let number = vike_hub_protocol::catalog_id::number_of("strategy.build.compile_failed").0;
    // msgpack's `uint 64` (the number is past `u32::MAX`): its marker, then its eight big-endian bytes
    let coded: Vec<u8> = std::iter::once(0xcf).chain(number.to_be_bytes()).collect();
    assert!(number > u64::from(u32::MAX), "{number:#x}");
    assert!(wire.windows(9).any(|w| w == coded.as_slice()), "the id rides as its number");
    assert!(!wire.windows(29).any(|w| w == b"strategy.build.compile_failed"), "never its word");
    let (_, wire) = msgpack(&responses[0]);
    assert!(!wire.windows(6).any(|w| w == b"folder"), "positional: no field name on the wire");
    let (_, wire) = msgpack(&requests[0]);
    assert!(!wire.windows(6).any(|w| w == b"caller"), "positional: no field name on the wire");
}

/// **A refused Build's frame shows no path of this machine, and the journal line keeps it** (row 11.4): the
/// serve loop writes [`build_refusal_line`] from the refusal as built and answers [`user_paths`]' rewrite of it,
/// rows included (`PROTO_VERSION` 7), positional on the wire like every frame.
#[test]
fn a_refused_builds_frame_names_no_path_of_the_box_and_the_journal_line_does() {
    use crate::diagnostics::CompileFailure;
    use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};
    let sources = BuildSources::Tree(PathBuf::from("/srv/box/checkout"));
    let env = vec![("CARGO_HOME".to_string(), "/srv/box/.cargo".to_string())];
    let paths = user_paths(
        &sources,
        Path::new("/srv/box/builds"),
        &env,
        UserSource::Strategy("trend/a.rs".to_string()),
    );

    let io = render::RefusalBuilderBuild::Io {
        why: "writing /srv/box/builds/sdk-3/f/a.so: disk full".into(),
    };
    let line = build_refusal_line("trend/a.rs", &"c".repeat(64), &io);
    assert!(
        line.contains("/srv/box/builds/sdk-3/f/a.so"),
        "the operator reads the whole path: {line}"
    );
    let frame = HubRefusal::from(paths.refusal(io));
    assert!(frame.text.contains("<build>/sdk-3/f/a.so"), "{}", frame.text);
    assert!(!format!("{frame:?}").contains("/srv/"), "a path of the box in the frame: {frame:?}");

    let compile = render::RefusalBuilderBuild::Compile {
        diagnostics: CompileFailure {
            text: "error[E0425]: cannot find value `x`\n  --> src/strategy.rs:3:5\nnote: defined here\n  --> \
                   /srv/box/checkout/crates/vike-model/src/lib.rs:1:1\n"
                .to_string(),
            rows: vec![SourceDiagnostic {
                file: Some("src/strategy.rs".to_string()),
                line: Some(3),
                column: Some(5),
                severity: DiagnosticSeverity::Error,
                message: "cannot find value `x`".to_string(),
                code: Some("E0425".to_string()),
            }],
        },
    };
    let frame = HubRefusal::from(paths.refusal(compile));
    assert_eq!(frame.diagnostics.len(), 1);
    assert_eq!(frame.diagnostics[0].file.as_deref(), Some("trend/a.rs"));
    assert!(frame.text.contains("--> trend/a.rs:3:5"), "{}", frame.text);
    assert!(frame.text.contains("--> <sdk>/crates/vike-model/src/lib.rs:1:1"), "{}", frame.text);
    assert!(!format!("{frame:?}").contains("/srv/"), "a path of the box in the frame: {frame:?}");
    let response = Response::BuildErr(frame);
    assert_eq!(msgpack(&response).0, format!("{response:?}"), "the rows ride the positional frame");
}

/// **An ask is held to the device that signed** (row 7.1, PURE): the caller a frame names must be the
/// signing device's own, and `live` is the tradehub's alone, at no other priority — so the research side
/// cannot pass itself off as the tradehub or jump ahead of a live mount.
#[test]
fn an_ask_is_held_to_the_device_that_signed() {
    let signed = |own: ServerDevice| Person {
        key_id: "nk-x".into(),
        person: own.person.into(),
        device: own.device.into(),
        role: own.role,
        user: LOCAL_USER_ID.into(),
        tariff: None,
    };
    let (tradehub, backtesthub) = (signed(TRADEHUB_DEVICE), signed(BACKTESTHUB_DEVICE));
    let user =
        Asker { caller: Caller::Backtesthub { user: "u-42".into() }, priority: Priority::User };
    assert_eq!(live().refusal(&tradehub), None);
    assert_eq!(research().refusal(&backtesthub), None);
    assert_eq!(user.refusal(&backtesthub), None);
    let id = |refusal: Option<RefusalBuilderCaller>| refusal.map(|r| r.id().word());
    assert_eq!(id(live().refusal(&backtesthub)), Some("strategy.builder.caller.not_the_signer"));
    assert_eq!(id(research().refusal(&tradehub)), Some("strategy.builder.caller.not_the_signer"));
    let jumped = Asker { caller: Caller::Backtesthub { user: LOCAL_USER_ID.into() }, ..live() };
    assert_eq!(
        id(jumped.refusal(&backtesthub)),
        Some("strategy.builder.caller.live_is_the_tradehubs")
    );
    let slow = Asker { priority: Priority::Owner, ..live() };
    assert_eq!(id(slow.refusal(&tradehub)), Some("strategy.builder.caller.live_is_the_tradehubs"));
    let owner = signed(vike_hub_protocol::access::OWNER_SERVER_DEVICE);
    let words = live().refusal(&owner).expect("the owner's device is no daemon").to_string();
    assert!(words.contains("server/tradehub") && words.contains("owner/server"), "{words}");
    assert!(Priority::Live < Priority::Owner && Priority::Owner < Priority::User, "first first");
}

/// The whole exchange over a real socket, the production client against the production connection
/// handler over the list [`devices_in`] reads: the hubs' handshake signed by each daemon's own device
/// key, the status block, a `Build` and a `BuildStudy` each refused back in its words, the backtesthub's
/// key naming the tradehub refused before anything runs, and a key the list does not hold denied. No
/// cargo runs: the tree is no source tree, so every build is refused at once.
#[test]
fn the_client_and_the_service_speak_the_whole_exchange() {
    use crate::client::{RefusalBuilderBuildRequest, build_remote, build_study_remote};
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr").to_string();
    let (store, keys) = store_granting(&[TRADEHUB_DEVICE, BACKTESTHUB_DEVICE]);
    let (tradehub, backtesthub) = (&keys[0], &keys[1]);
    let served = served_over(store.path());
    let (bare, out) = (tempfile::tempdir().expect("tree"), tempfile::tempdir().expect("out"));
    let (root, out_dir) = (bare.path().to_path_buf(), out.path().to_path_buf());
    let server = thread::spawn(move || {
        let sources = BuildSources::Tree(root);
        let pin = render::CargoHomePin::disabled();
        for _ in 0..5 {
            let (stream, _) = listener.accept().expect("accept");
            handle_connection(stream, &served, &out_dir, 1, &sources, "cargo", &[], &pin);
        }
    });
    // The status block every hub answers, on this positional wire too.
    let status = crate::client::status_remote(&addr, tradehub).expect("the status block");
    assert_eq!((status.daemon.as_str(), status.ready), ("strategy-builder", true));
    assert!(status.build.starts_with("git "), "{}", status.build);
    // The builder's refusal crosses with its id, and the client's carrier shows that id, once: the line a hub's
    // builder seam hands on (`BuildFileError::carried`) and a surface renders.
    let refused = |answer: Result<crate::client::Built, RefusalBuilderBuildRequest>| match answer {
        Err(RefusalBuilderBuildRequest::Compile { refusal }) => {
            let error = RefusalBuilderBuildRequest::Compile { refusal: refusal.clone() };
            let shown = error.rendered();
            assert!(shown.starts_with(&format!("error [{}]: ", refusal.id)), "{shown}");
            assert_eq!(shown.matches("error [").count(), 1, "one id: {shown}");
            assert_eq!(error.carried().rendered(), shown, "the carried form shows the same line");
            (refusal.id, refusal.text)
        }
        other => panic!("expected the builder's refusal, got {other:?}"),
    };
    let build = |key: &DeviceKey, asker: &Asker| {
        refused(build_remote(&addr, key, asker, "probe.rs", "pub fn events<B>() {}\n", None, ""))
    };
    let (id, words) = build(tradehub, &live());
    assert_eq!(id, "strategy.build.sdk_unusable");
    assert!(words.contains("neither an installed SDK"), "{words}");
    let study = [("probe.rs".to_string(), "// a study\n".to_string())];
    let (id, words) = refused(build_study_remote(&addr, backtesthub, &research(), "probe", &study));
    assert_eq!(id, "strategy.build.sdk_unusable");
    assert!(words.contains("neither an installed SDK"), "{words}");
    // The research side signing as itself and naming the tradehub: refused before the tree is looked at.
    let (id, words) = build(backtesthub, &live());
    assert_eq!(id, "strategy.builder.caller.not_the_signer");
    assert!(words.contains("server/backtesthub"), "{words}");
    let (stranger, _) = DeviceKey::generate().expect("a device key");
    match build_remote(&addr, &stranger, &live(), "probe.rs", "pub fn events<B>() {}\n", None, "") {
        Err(RefusalBuilderBuildRequest::AuthDenied { reason }) => {
            assert_eq!(reason, ACCESS_DENIED);
        }
        other => panic!("a key the list does not hold is denied, got {other:?}"),
    }
    server.join().expect("the server thread");
}

/// One tree (`--workspace-root`) builds an SDK override only when it IS that SDK: an installed SDK's
/// snapshot builds its own number and refuses another's in words; a checkout (SDK dev) refuses every
/// number. No override builds the tree as it is.
#[test]
fn one_tree_builds_an_override_only_when_it_is_that_sdk() {
    let snapshot = tempfile::tempdir().expect("snapshot");
    vike_rust_strategy::sdk::SdkMarker::of_snapshot(snapshot.path(), 3, "0123456789", 15)
        .write(snapshot.path())
        .expect("the marker");
    let one = BuildSources::Tree(snapshot.path().to_path_buf());
    assert_eq!(one.tree_for(None, Some(3)).ok(), Some(snapshot.path().to_path_buf()));
    assert_eq!(one.tree_for(None, None).ok(), Some(snapshot.path().to_path_buf()));
    let why = one.tree_for(None, Some(4)).expect_err("another SDK").to_string();
    assert!(why.contains("asks for SDK 4") && why.contains("SDK 3 at"), "{why}");
    assert!(why.contains("--sdk-root"), "the fix: {why}");

    // A file's pin, the same: its own SDK builds, another's is refused naming both.
    let pinning = |n: u32| {
        format!("//! ```toml\n//! [strategy]\n//! sdk = {n}\n//! ```\npub fn events<B>() {{}}\n")
    };
    assert_eq!(one.tree_for(Some(&pinning(3)), None).ok(), Some(snapshot.path().to_path_buf()));
    let why = one.tree_for(Some(&pinning(5)), None).expect_err("another SDK pinned").to_string();
    assert!(why.contains("this file pins") && why.contains("SDK 5"), "{why}");
    assert!(why.contains("SDK 3 at"), "{why}");

    let checkout = tempfile::tempdir().expect("checkout");
    std::fs::create_dir(checkout.path().join(".git")).expect("plant .git");
    let dev = BuildSources::Tree(checkout.path().to_path_buf());
    assert_eq!(dev.tree_for(None, None).ok(), Some(checkout.path().to_path_buf()));
    let why = dev.tree_for(None, Some(3)).expect_err("a checkout is no SDK 3").to_string();
    assert!(why.contains("asks for SDK 3") && why.contains("SDK dev"), "{why}");
    let ignored = dev.tree_for(Some(&pinning(5)), None);
    assert_eq!(ignored.ok(), Some(checkout.path().to_path_buf()), "SDK dev ignores a pin");
}

/// **A pinned file against a one-snapshot builder of another number is refused**, over the real
/// socket: the builder started on SDK 3's tree answers a file pinning SDK 5 with a `BuildErr` naming
/// both, before anything is built, and never builds it as SDK 3.
#[test]
fn a_pinned_file_against_a_builder_of_another_sdk_is_refused() {
    use crate::client::{RefusalBuilderBuildRequest, build_remote};
    let snapshot = tempfile::tempdir().expect("snapshot");
    vike_rust_strategy::sdk::SdkMarker::of_snapshot(snapshot.path(), 3, "0123456789", 15)
        .write(snapshot.path())
        .expect("the marker");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr").to_string();
    let (store, keys) = store_granting(&[TRADEHUB_DEVICE]);
    let served = served_over(store.path());
    let (root, out) = (snapshot.path().to_path_buf(), tempfile::tempdir().expect("out"));
    let out_dir = out.path().to_path_buf();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let pin = render::CargoHomePin::disabled();
        let sources = BuildSources::Tree(root);
        handle_connection(stream, &served, &out_dir, 1, &sources, "cargo", &[], &pin);
    });
    let pinned = "//! ```toml\n//! [strategy]\n//! sdk = 5\n//! ```\npub fn events<B>() {}\n";
    match build_remote(&addr, &keys[0], &live(), "trend/pinned.rs", pinned, None, "") {
        Err(RefusalBuilderBuildRequest::Compile { refusal }) => {
            let words = refusal.text;
            assert!(words.contains("this file pins") && words.contains("SDK 5"), "{words}");
            assert!(words.contains("SDK 3 at") && words.contains("--sdk-root"), "{words}");
        }
        other => panic!("a pin of another SDK is refused, got {other:?}"),
    }
    server.join().expect("the server thread");
    assert!(!out.path().join("sdk-3").exists(), "nothing was built");
}

/// Exactly one source: a tree or the installed SDKs; both are refused by the reader of the line only
/// at the start (`run`), so the line itself takes either.
#[test]
fn the_sdk_root_is_read_beside_the_workspace_root() {
    let Ok(args) = read_args(&line(&["--sdk-root", " /srv/v "])) else { panic!("a run") };
    assert_eq!((args.sdk_root, args.workspace_root), (Some(PathBuf::from("/srv/v")), None));
    let err = read_args(&line(&["--sdk-root="])).expect_err("a blank root");
    assert!(err.text.contains("needs a non-empty value"), "{}", err.text);
}

#[test]
fn bind_address_is_always_loopback_regardless_of_port() {
    for port in [0u16, 1, 7881, 65535] {
        let addr = bind_address(port);
        assert!(addr.ip().is_loopback(), "port {port} produced a non-loopback bind: {addr}");
        assert_eq!(addr.port(), port);
    }
}

fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// A scratch SETTINGS DIRECTORY holding a real, empty settings database.
fn empty_store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a scratch settings directory");
    vike_secrets::plant_settings_rows(dir.path(), &vike_secrets::StoredSettings::default())
        .expect("create the store");
    dir
}

/// [`empty_store`] holding a fresh device key for each of `owns`, stored and granted on its access list in one
/// transaction, as `vike-trader backend mint-missing` grants a server device; the keys come back in that order.
fn store_granting(owns: &[ServerDevice]) -> (tempfile::TempDir, Vec<DeviceKey>) {
    let dir = empty_store();
    let keys = owns
        .iter()
        .map(|own| {
            let (key, pkcs8) = DeviceKey::generate().expect("a device key");
            let row = vike_secrets::access::AccessKeyRow {
                key_id: key.key_id(),
                person: own.person.into(),
                device: own.device.into(),
                role: own.role.stored().into(),
                public_key: key.public_key().to_vec(),
                granted_ms: 1,
                revoked_ms: None,
            };
            vike_secrets::access::device_key_grant(dir.path(), &pkcs8, &row).expect("grant it");
            key
        })
        .collect();
    (dir, keys)
}

/// The store a boot opens over `dir`, under the builder's scope.
fn store_at(dir: &Path) -> vike_secrets::CredentialStore {
    vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(dir)),
        vike_secrets::CredentialScope::NoVenueKeys,
    )
}

/// The service's keys over `dir`'s access list, as [`run`] reads them before its jail.
fn served_over(dir: &Path) -> HubKeys {
    devices_in(&store_at(dir)).expect("the admitted devices").0
}

/// The environment map a daemon's root hands `crate::client::device_key`: only the store's LOCATION (the loader
/// input every no-boot root takes).
fn env_locating(dir: &Path) -> HashMap<String, String> {
    vars(&[(vike_secrets::SETTINGS_DIR_ENV, dir.to_str().expect("a UTF-8 path"))])
}

/// ⚠ **The service admits the two daemons and nobody else** (row 7.1): of an access list holding the owner's
/// server device, a person's device and the two daemons', the list [`devices_in`] reads holds the tradehub's and
/// the backtesthub's rows alone, each by its key id, and its line names both. No secret byte is read: the
/// service holds public halves only.
#[test]
fn the_service_admits_the_two_daemons_and_nobody_else() {
    use vike_hub_protocol::access::OWNER_SERVER_DEVICE;
    let alice = ServerDevice { person: "alice", device: "pc", ..OWNER_SERVER_DEVICE };
    let (dir, keys) =
        store_granting(&[OWNER_SERVER_DEVICE, alice, TRADEHUB_DEVICE, BACKTESTHUB_DEVICE]);
    let (served, line) = devices_in(&store_at(dir.path())).expect("the admitted devices");
    let list = served.access().expect("the service's keys carry the list");
    let listed: Vec<bool> = keys.iter().map(|key| list.entry(&key.key_id()).is_some()).collect();
    assert_eq!(listed, [false, false, true, true], "the owner's and a person's rows stay out");
    assert!(!served.has(Scope::Read) && !served.has(Scope::Write), "no shared key admits anything");
    assert!(line.contains(&format!("server/tradehub ({})", keys[2].key_id())), "{line}");
    assert!(line.contains(&format!("server/backtesthub ({})", keys[3].key_id())), "{line}");
    assert!(!line.contains("NOT "), "{line}");
}

/// A daemon whose row is missing (or revoked) is named on the line with the command that mints it, and the
/// service still serves the other; with neither, it refuses to start, naming both rows and that command.
#[test]
fn no_admitted_daemon_refuses_the_start_naming_the_command_that_mints_it() {
    let (one, _) = store_granting(&[TRADEHUB_DEVICE]);
    let (_, line) = devices_in(&store_at(one.path())).expect("one daemon is enough");
    assert!(
        line.contains("NOT server/backtesthub") && line.contains("backend mint-missing"),
        "{line}"
    );

    let revoked = store_granting(&[TRADEHUB_DEVICE]).0;
    vike_secrets::access::revoke_access(revoked.path(), "server", Some("tradehub"), 2)
        .expect("revoke");
    let owner_only = store_granting(&[vike_hub_protocol::access::OWNER_SERVER_DEVICE]).0;
    let nowhere = tempfile::tempdir().expect("a directory with no store");
    for (what, dir) in [
        ("an empty list", empty_store()),
        ("a revoked row", revoked),
        ("the owner's device alone", owner_only),
        ("no store at all", nowhere),
    ] {
        let refusal = devices_in(&store_at(dir.path())).expect_err(what);
        assert_eq!(refusal.id().word(), "strategy.builder.devices.none", "{what}");
        let text = refusal.rendered();
        assert!(
            text.contains("server/tradehub") && text.contains("server/backtesthub"),
            "{what}: {text}"
        );
        assert!(text.contains("vike-trader backend mint-missing"), "{what}: {text}");
        if what == "no store at all" {
            // The jail cannot tell a pre-split store from none: the split comes first, then the init.
            let split = text.find("vike-trader secrets split").expect("the split cure");
            let init = text.find("vike-trader secrets init").expect("the init cure");
            assert!(split < init && text.contains("rows/settings.db"), "{text}");
        }
    }
    let none =
        vike_secrets::CredentialStore::open(None, vike_secrets::CredentialScope::NoVenueKeys);
    let refusal = devices_in(&none).expect_err("no store located");
    assert!(refusal.to_string().contains("none located"), "{refusal}");
}

/// Gives a folder made read-only back its write bit when dropped, so the temp tree can be removed.
#[cfg(unix)]
struct Writable(std::path::PathBuf);

#[cfg(unix)]
impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// ⚠ **The unit's jail binds `settings/rows/` read-only and nothing else of `settings/`**
/// (`deploy/vike-strategy-builder.service`): a split store's `settings.db` ALONE in its folder, both read-only,
/// no `db/` folder beside it (no `keys.db`, no `vike.db`), admits the two daemons. The read-only half is skipped
/// where mode bits do not bind this process (root): a reader that opened for write would fail it, as in the jail.
#[test]
fn a_split_settings_db_alone_admits_the_two_daemons() {
    let (dir, keys) = store_granting(&[TRADEHUB_DEVICE, BACKTESTHUB_DEVICE]);
    // The fixture may be born split (`create_store`) or split here: either way `settings.db` is the rows' file.
    let split = vike_secrets::split_store_in(dir.path()).expect("split the store");
    assert!(
        matches!(
            split,
            vike_secrets::StoreSplit::Split(_) | vike_secrets::StoreSplit::AlreadySplit
        ),
        "{split}"
    );
    let jail = tempfile::tempdir().expect("the jail's view of settings/");
    let rows = vike_secrets::split_db_path_in(jail.path());
    let folder = rows.parent().expect("rows/");
    std::fs::create_dir_all(folder).expect("rows/");
    std::fs::copy(vike_secrets::split_db_path_in(dir.path()), &rows).expect("settings.db alone");
    assert!(!jail.path().join(vike_secrets::DB_DIR).exists(), "no db/ folder in the jail");
    #[cfg(unix)]
    let _writable = {
        use std::os::unix::fs::PermissionsExt;
        let guard = Writable(folder.to_path_buf());
        let chmod = |path: &Path, bits: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits))
        };
        chmod(rows.as_path(), 0o444).expect("the file read-only");
        chmod(folder, 0o555).expect("the folder read-only");
        if std::fs::OpenOptions::new().append(true).open(&rows).is_ok() {
            eprintln!("SKIP the read-only half: this process ignores mode bits (root)");
        }
        guard
    };
    let (served, line) = devices_in(&store_at(jail.path())).expect("settings.db alone admits them");
    let list = served.access().expect("the service's keys carry the list");
    assert!(keys.iter().all(|key| list.entry(&key.key_id()).is_some()), "{line}");
    assert!(!line.contains("NOT "), "{line}");
}

/// ⚠ A store that EXISTS and will not open is an ERROR, never "no device": a permissions fault or a damaged
/// file wearing the not-configured answer is the failure this variant keeps apart, on both sides of the socket.
/// And the refusal names the reason — never a byte of what the file holds.
#[test]
fn an_unreadable_store_is_an_error_and_not_a_missing_device() {
    let dir = tempfile::tempdir().expect("scratch");
    let db = vike_secrets::db_path_in(dir.path());
    std::fs::create_dir_all(db.parent().expect("a parent")).expect("the db directory");
    std::fs::write(&db, "this-is-not-a-database-planted-bytes-7f3a").expect("plant a bad store");
    let served = devices_in(&store_at(dir.path())).map(|_| ()).expect_err("unreadable");
    let dialled = crate::client::device_key(&env_locating(dir.path()), None, &Caller::Tradehub)
        .map(|_| ())
        .expect_err("unreadable");
    for refusal in [served, dialled] {
        assert!(matches!(refusal, RefusalBuilderDevice::Unreadable { .. }), "{refusal:?}");
        let text = refusal.to_string();
        assert!(text.contains("could not be read"), "{text}");
        assert!(
            !text.contains("planted-bytes-7f3a"),
            "the file's contents reached the refusal: {text}"
        );
    }
}

/// **A daemon signs with its OWN device key** (`crate::client::device_key`): the tradehub's row for the tradehub
/// and the backtesthub's for the backtesthub, never the box's first key; a caller whose row is absent is refused
/// before anything is dialled, naming its device and the command that mints it.
#[test]
fn a_daemon_signs_with_its_own_device_key() {
    use crate::client::device_key;
    let (dir, keys) = store_granting(&[
        vike_hub_protocol::access::OWNER_SERVER_DEVICE,
        TRADEHUB_DEVICE,
        BACKTESTHUB_DEVICE,
    ]);
    let env = env_locating(dir.path());
    let tradehub = device_key(&env, None, &Caller::Tradehub).expect("the tradehub's key");
    assert_eq!(tradehub.key_id(), keys[1].key_id());
    let backtesthub = device_key(&env, None, &research().caller).expect("the backtesthub's key");
    assert_eq!(backtesthub.key_id(), keys[2].key_id());

    // A fenced daemon signs with what its boot read before `keys.db` closed (row 1.3); no store is located here.
    let read = vike_secrets::access::device_key_named(
        dir.path(),
        TRADEHUB_DEVICE.person,
        TRADEHUB_DEVICE.device,
    )
    .map_err(|e| e.to_string());
    let nowhere = std::collections::HashMap::new();
    let held = device_key(&nowhere, Some(&read), &Caller::Tradehub).expect("the boot's read");
    assert_eq!(held.key_id(), keys[1].key_id());
    // ...a boot read of another device (the backtesthub's falls back to this box's first) is no key of the caller's,
    let other = device_key(&nowhere, Some(&read), &research().caller).map(|_| ());
    assert!(matches!(other, Err(RefusalBuilderDevice::KeyMissing { .. })), "{other:?}");
    // ...and a boot read that failed is the fault it was, never "no key".
    let fault = Err("keys.db: permission denied".to_string());
    let failed = device_key(&nowhere, Some(&fault), &Caller::Tradehub).map(|_| ());
    assert!(matches!(failed, Err(RefusalBuilderDevice::Unreadable { .. })), "{failed:?}");

    let (owner_only, _) = store_granting(&[vike_hub_protocol::access::OWNER_SERVER_DEVICE]);
    let refusal = device_key(&env_locating(owner_only.path()), None, &Caller::Tradehub)
        .map(|_| ())
        .expect_err("no tradehub row");
    assert_eq!(refusal.id().word(), "strategy.builder.device_key.missing");
    let text = refusal.to_string();
    assert!(text.contains("`server/tradehub`") && text.contains("backend mint-missing"), "{text}");
}

/// The line never carries rustc's diagnostics, because rustc QUOTES the source it is
/// complaining about — the one variant whose text would put a user's code in the journal.
#[test]
fn a_compile_refusal_logs_that_it_failed_and_not_what_the_source_said() {
    let quoted_source = "fn proprietary_edge_7f3a() { let signal = secret_weighting( }";
    let err = render::RefusalBuilderBuild::Compile {
        diagnostics: format!(
            "error: expected expression\n --> src/lib.rs:12:48\n   |\n12 | {quoted_source}\n"
        )
        .as_str()
        .into(),
    };
    let line = build_refusal_line("mean_revert", &"a".repeat(64), &err);
    assert!(line.contains("REFUSED [compile-error]"), "{line}");
    assert!(!line.contains("proprietary_edge_7f3a"), "the source leaked into the log: {line}");
    assert!(!line.contains("secret_weighting"), "the source leaked into the log: {line}");
}

/// An SDK refusal (a retired pin, decision 0296) names the reason and the fix — the operator's whole
/// remedy — on ONE line.
#[test]
fn an_sdk_refusal_names_the_reason_and_the_fix_on_one_line() {
    let err = render::RefusalBuilderBuild::Sdk {
        why: "the SDK this file pins (`[strategy] sdk`) cannot be built: SDK 1 is retired\n\
             on this vike: move the file to SDK 4 (`vike-trader strategy migrate <FILE> --to 4`)"
            .to_string(),
    };
    let line = build_refusal_line("s", &"b".repeat(64), &err);
    assert!(line.contains("REFUSED [sdk]"), "{line}");
    assert!(line.contains("SDK 1 is retired") && line.contains("migrate <FILE> --to 4"), "{line}");
    assert!(!line.contains('\n'), "a refusal must be ONE journal line: {line:?}");
}

/// The name is the CALLER's string: a newline in it must not forge a second journal line, and
/// a megabyte of it must not become a megabyte of journal.
#[test]
fn a_hostile_strategy_name_cannot_forge_or_flood_a_journal_line() {
    let err =
        render::RefusalBuilderBuild::Toolchain { why: "could not run `cargo build`".to_string() };
    let forged = "x\nvike-strategy-builder: listening on 127.0.0.1:1";
    let line = build_refusal_line(forged, &"c".repeat(64), &err);
    assert!(!line.contains('\n'), "a newline in the name split the line: {line:?}");
    let long = "n".repeat(10_000);
    let line = build_refusal_line(&long, &"d".repeat(64), &err);
    assert!(line.len() < 400, "the name was not capped: {} bytes", line.len());
}

/// The accepted socket carries `TCP_NODELAY` (`vike_hub_protocol::frame::configure_hub_stream`), as
/// every node server's does. Read off the socket itself rather than timed, so it holds on any OS: a
/// clone of the accepted stream is the same socket, and once the `Welcome` answering a `Hello` has
/// arrived the server is past the line that arms it.
#[test]
fn the_accepted_socket_has_nagle_off() {
    use vike_hub_protocol::frame::write_frame;
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let mut client = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
    let (accepted, _) = listener.accept().expect("accept");
    let clone = accepted.try_clone().expect("clone the accepted socket");
    assert!(!clone.nodelay().expect("read TCP_NODELAY"), "guard: a fresh socket has Nagle on");
    let (store, _) = store_granting(&[TRADEHUB_DEVICE]);
    let keys = served_over(store.path());
    let served = thread::spawn(move || {
        let out = tempfile::tempdir().expect("out dir");
        let pin = render::CargoHomePin::disabled();
        let sources = BuildSources::Tree(PathBuf::from("."));
        handle_connection(accepted, &keys, out.path(), 1, &sources, "cargo", &[], &pin);
    });
    write_frame(&mut client, &HandshakeFrame::Hello { proto_version: PROTO_VERSION })
        .expect("hello");
    match vike_hub_protocol::frame::read_frame::<_, HandshakeReply>(&mut client).expect("welcome") {
        HandshakeReply::Welcome { proto_version, nonce: Some(_), .. } => {
            assert_eq!(proto_version, PROTO_VERSION);
        }
        other => panic!("expected a keyed Welcome, got {other:?}"),
    }
    assert!(clone.nodelay().expect("read TCP_NODELAY"), "the accepted socket has Nagle on");
    drop(client); // the server's answer read sees EOF and the connection thread ends
    served.join().expect("the connection thread ends when the client hangs up");
}

/// **The connection ceiling**: past [`MAX_CONNECTIONS`] a connection is dropped WITHOUT a reply, as the hubs
/// drop theirs, and a slot a closed connection frees is served again. Each served connection is one whose
/// `Hello` is answered with the `Welcome`, held open in its handshake.
#[test]
fn the_connection_past_the_cap_is_dropped_unanswered_and_a_freed_slot_serves_again() {
    use std::time::Duration;
    use vike_hub_protocol::frame::write_frame;
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr");
    let (store, _) = store_granting(&[TRADEHUB_DEVICE]);
    let keys = served_over(store.path());
    let (out, tree) = (tempfile::tempdir().expect("out"), tempfile::tempdir().expect("tree"));
    let (out_dir, root) = (out.path().to_path_buf(), tree.path().to_path_buf());
    thread::spawn(move || {
        let sources = BuildSources::Tree(root);
        let pin = render::CargoHomePin::disabled();
        serve(listener, keys, out_dir, 1, sources, "cargo".into(), Vec::new(), pin)
    });
    // A connection the service SERVED (its `Hello` answered); `None` when it was dropped unanswered.
    let served = || -> Option<TcpStream> {
        let mut stream = TcpStream::connect(addr).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: PROTO_VERSION }).ok()?;
        match vike_hub_protocol::frame::read_frame::<_, HandshakeReply>(&mut stream) {
            Ok(HandshakeReply::Welcome { .. }) => Some(stream),
            _ => None,
        }
    };
    let mut held: Vec<TcpStream> = (0..MAX_CONNECTIONS)
        .map(|n| served().unwrap_or_else(|| panic!("connection {n} was refused under the cap")))
        .collect();
    assert!(served().is_none(), "the connection past MAX_CONNECTIONS was served");

    drop(held.pop());
    // The slot frees when its thread reads the close: poll rather than sleep a guess.
    let served_again = (0..50).any(|_| {
        if served().is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
        false
    });
    assert!(served_again, "a closed connection's slot was never released");
}
