use super::*;
use std::assert_matches;
use vike_data::TimestampRange;

/// **A run's refusal is its frame's id and words, never a class read off them** (the strings audit's D1, protocol 10):
/// the server's `strategy: ` refusal, a line that merely OPENS with `data: ` and an older peer's id-less words are each
/// shown whole, the id the CLI and MCP show leading.
#[test]
fn a_refused_run_shows_its_id_and_its_words_whole() {
    use vike_backtesthub_client::refusals::{RefusalBacktesthubRun, call_error};
    let strategy = call_error(RefusalBacktesthubRun::Strategy { why: "nope".into() }.into());
    let data_word =
        HubCallError::Refused { id: None, text: "data: only the opening word".into(), error: None };
    for (error, shown) in [
        (strategy, "error [backtest.run.strategy]: strategy: nope"),
        (data_word, "data: only the opening word"),
    ] {
        match refused(error) {
            RunError::Data(line) => assert_eq!(line, shown),
            other => panic!("a refusal is shown whole, got {other:?}"),
        }
    }
}

#[test]
fn backend_defaults_to_local() {
    // The default is the DAEMON now; `Local` is gone. See `impl Default for StudioRunBackend`.
    assert_eq!(
        StudioRunBackend::default(),
        StudioRunBackend::Source { address: DEFAULT_BACKTEST_ADDRESS.to_string() }
    );
}

/// **The backend may not DEFAULT to the datahub's address**, because every verb it sends is
/// `Plane::Backtest` and that daemon refuses those by plane — which sends the reader looking for a
/// key they do not need, rather than at the port they do.
///
/// ⚠ This test used to be `assert_ne!(DEFAULT_BACKTEST_ADDRESS, DEFAULT_REMOTE_ADDR)`, and it
/// PASSED for the whole time [`StudioRunBackend::Source`] was defaulting to 7878 — it asked whether the
/// two constants differed, which was exactly the defect wearing its own guard. The question is
/// not "are they different" but "does it name the DATA daemon", so it is asked of the real
/// `StudioRunBackend` value against the authority, `vike_config::DEFAULT_DATAHUB_ADDRESS`, rather than of
/// a local constant that could drift with the thing it checks.
#[test]
fn no_offloading_backend_defaults_to_the_datahub() {
    let backend = StudioRunBackend::source_default();
    let address = backend.address();
    assert_ne!(
        address,
        vike_config::DEFAULT_DATAHUB_ADDRESS,
        "{backend:?} defaults to the DATA daemon, which refuses every Run* verb by plane"
    );
    assert_eq!(address, vike_config::DEFAULT_BACKTEST_ADDRESS, "{backend:?}");
    // ...and the CONTROL: the address this must not be is a real, different one, so the
    // assertion above is not passing because both sides are empty or equal by construction.
    assert_ne!(vike_config::DEFAULT_DATAHUB_ADDRESS, vike_config::DEFAULT_BACKTEST_ADDRESS);
}

/// This PC's device key as every hub dial of Studio carries it (decision 0288): an empty shared pair
/// around the device.
fn device_keys() -> HubKeys {
    let (device, _) = vike_hub_protocol::access::DeviceKey::generate().expect("a device key");
    HubKeys::of_device(device)
}

/// The refusal a keyed backtesthub hands Studio names how this PC's device gets on the server's list
/// as the desktop around Studio offers it (the Server group's Connect and Join, the Access group's Set
/// role at `backtester`, the role every run is open to), never a `vike-trader` verb a desktop user does not have, whether the PC holds no
/// device key or the server refused the one it holds, and keeps the server's own word. No restart is
/// asked for (the desktop seeds Studio's key again when a connect moves it). It names no retired
/// shared key: no hub reads one since decision 0288's cutover.
#[test]
fn a_refused_studio_is_told_how_to_register_its_device() {
    for held in [false, true] {
        let message = device_refusal_message("127.0.0.1:17880", held, "access denied");
        for needle in [
            "Data Manager → Backend → Server",
            "Connect over ssh",
            "Connect the server on this computer",
            "Join",
            "Data Manager → Backend → Access",
            "the role `backtester`",
            "Set role",
            "access denied",
            "127.0.0.1:17880",
        ] {
            assert!(message.contains(needle), "held={held}: missing {needle:?}: {message}");
        }
        assert!(
            !message.contains("vike-trader"),
            "held={held}: a verb the desktop does not offer: {message}"
        );
        assert!(!message.contains("secrets set"), "held={held}: a retired key route: {message}");
        assert!(
            !message.contains("restart"),
            "held={held}: a restart Studio does not need: {message}"
        );
    }
    assert!(device_refusal_message("a", false, "x").contains("holds no device key"));
    assert!(device_refusal_message("a", true, "x").contains("refused this PC's device key"));
}

/// ⚠ **STUDIO'S OWN RUN PATH, holding this PC's device key, pointed at a DATA-plane server, sends
/// nothing after its `Hello`.** This is the production call `StudioState::start_run` makes, not
/// the client crate's constructor on its own — so it also fails if [`connect`] ever signs the
/// key through the UNGUARDED `connect_authed`, which the client crate's own tests cannot see. A device
/// listed at `trader` on the datahub too would otherwise open a Write session there.
#[test]
fn a_run_holding_the_device_key_sends_nothing_to_a_data_plane_server() {
    use std::io::Read;
    // ⚠ The fake answers at the DATAHUB's own version, as a real one does: since backtesthub
    // protocol 9 the two planes' numbers differ, and the dial must still read "the DATA daemon"
    // (`vike_hub_protocol::conn::HubConnection` names the daemon before it compares the versions).
    use vike_datahub_client::PROTO_VERSION;
    use vike_hub_protocol::auth::FEATURE_AUTH;
    use vike_hub_protocol::frame::{read_frame, write_frame};
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
    use vike_hub_protocol::plane::DATA_PLANE_SENTINEL;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let address = listener.local_addr().expect("local_addr").to_string();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        assert_matches!(
            read_frame::<_, HandshakeFrame>(&mut stream),
            Ok(HandshakeFrame::Hello { .. })
        );
        write_frame(
            &mut stream,
            &HandshakeReply::Welcome {
                proto_version: PROTO_VERSION,
                features: vec![DATA_PLANE_SENTINEL.to_string(), FEATURE_AUTH.to_string()],
                nonce: Some([9u8; 32]),
                catalog: None,
            },
        )
        .expect("welcome");
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).expect("timeout");
        let mut after_hello = Vec::new();
        let _ = stream.read_to_end(&mut after_hello);
        after_hello
    });

    let key = device_keys();
    let slice = DataSlice::bars(
        "binance",
        "BTCUSDT",
        "1h",
        TimestampRange { start: Some(0), end: Some(1) },
    );
    let rhai = StrategySpec::rhai("fn on_bar(){}");
    let engine = StudioRunSettings::default();
    let dial = vike_client::resolved::hub_dial(&address, None);
    let err = run_backtesthub_slice_summary(&dial, Some(&key), &rhai, &slice, engine)
        .map(|_| ())
        .expect_err("a DATA-plane server must be refused for Studio's Write dial");
    assert!(err.to_string().contains("DATA daemon"), "{err}");
    let after_hello = server.join().expect("server thread");
    assert!(
        after_hello.is_empty(),
        "Studio's Run wrote {} byte(s) after its Hello to the DATA daemon while holding a \
             device key",
        after_hello.len()
    );
}

// The encode/decode tests that stood here (the spec and slice encoders, the result, sweep,
// walk-forward and error-line decoders) moved WITH their functions, beside the server halves they
// inverted; the spec and slice encoders went with the Studio's own run verbs (the research-cloud plan's
// row 5.4), the rest live in `crates/vike-studio-core/src/wire_run_tests.rs` and
// `crates/vike-backtesthub-client/src/wire_record_tests.rs`.

/// "Compare all" keeps every row, in order, a failed run as its sentence rather than dropped.
#[test]
fn compare_each_keeps_a_failed_row_as_its_sentence() {
    let rows = vec![
        ("ok".to_string(), StrategySpec::rhai("fn on_bar() {}")),
        ("broken".to_string(), StrategySpec::rhai("fn on_bar( {")),
    ];
    let out = compare_each(rows, |spec| match spec {
        StrategySpec::Rhai(src) if src.contains("( {") => {
            Err(RunError::Compile("unexpected `{`".to_string()))
        }
        _ => Ok(RunSummaryWire::default()),
    });
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0, "ok");
    assert!(out[0].1.is_ok());
    assert_eq!(out[1].0, "broken");
    assert!(out[1].1.as_ref().is_err_and(|e| e.contains("unexpected")), "{:?}", out[1].1);
}

// ⚠ `remote_store_tick_refusal` STOOD HERE AND IS DELETED, not ported.
//
// It walked the split-plane tick rule exhaustively, and the ONE refused cell it asserted
// was (remote store, tick slice, LOCAL backend) - a refusal that exists only because a
// local path was the thing being refused IN FAVOUR OF. `StudioRunBackend::Local` is gone
// (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`), so the
// cell is unreachable and a test asserting it would pass for a reason that no longer
// exists - which this tree treats as worse than no test at all.

// The funding-switch and Rhai-parameters negotiation tests that stood here went with the negotiation (the
// research-cloud plan's row 5.4): a run is a profile now, whose run sections and `[strategy.params]` every server reads.

/// **The file a run names** ([`run_file_of`]): an unsaved Rhai buffer becomes its DRAFT, `drafts/<16 hex>.rhai`, a
/// backtest only, declaring every key the run hands it (its values' and its grid's axes), its values kept as the
/// params; a file of the folder passes through with its SDK pin; a built artifact is refused, never run by name.
#[test]
fn a_rhai_buffer_runs_as_its_draft_and_a_file_as_itself() {
    let source = "fn on_bar() {}\n";
    let mut values = Params::new();
    values.insert("fast", 7_i64);
    let grid = vec![("slow".to_string(), vec![ParamValue::from(20_i64), ParamValue::from(30_i64)])];
    let spec =
        StrategySpec::RhaiWithParameters { source: source.to_string(), parameters: values.clone() };
    let draft = run_file_of(&spec, &grid).expect("a draft");
    let hex = draft
        .file
        .strip_prefix("drafts/")
        .and_then(|f| f.strip_suffix(".rhai"))
        .expect("a draft path");
    assert!(hex.len() == 16 && hex.chars().all(|c| c.is_ascii_hexdigit()), "{}", draft.file);
    let text = draft.draft.as_deref().expect("a draft's text, saved before the run");
    assert!(text.contains("runs_on = \"backtest\""), "{text}");
    assert!(text.contains("[params.fast]") && text.contains("[params.slow]"), "{text}");
    assert!(text.ends_with(source), "the buffer follows its header unchanged: {text}");
    assert_eq!((draft.sdk, &draft.params), (None, &values));

    let file = StrategySpec::File {
        file: "trend/momentum.rs".to_string(),
        params: values.clone(),
        sdk: Some(9),
    };
    let same = run_file_of(&file, &grid).expect("a file of the folder");
    let named = StudioRunFile {
        file: "trend/momentum.rs".to_string(),
        sdk: Some(9),
        params: values,
        draft: None,
    };
    assert_eq!(same, named);

    let artifact = StrategySpec::StrategyFile {
        name: "m".to_string(),
        sha: "ab".to_string(),
        params: Params::new(),
    };
    assert!(matches!(run_file_of(&artifact, &[]), Err(RunError::Strategy(_))));
}

/// **A scan's best point opens at the very overrides it ran under** (protocol 10's P2): the search's rows cross as
/// values under its names once (`axes`), and the profile the Studio sends for the best point is the one it sent when
/// each row named its overrides: `point_profile` over `fast = 5, slow = 20`, the first row's.
#[test]
fn the_best_point_opens_at_its_overrides_named_by_the_axes() {
    use vike_backtesthub_client::document::ParamscanRowSummaryDocument;
    use vike_backtesthub_client::proto::{
        FEATURE_PARAMSCAN_PROFILE_SUMMARY, FEATURE_RUN_CURVE, Response,
    };
    use vike_backtesthub_client::summary::{ParamscanProfileSummaryWire, ParamscanRowsPageWire};
    use vike_backtesthub_client::test_support::spawn_fake_peer;

    let pairs = |fast: i64| {
        vec![("fast".to_string(), ParamValue::Int(fast)), ("slow".into(), ParamValue::Int(20))]
    };
    let held: Vec<ParamscanRowSummaryDocument> = [5, 6]
        .map(|fast| ParamscanRowSummaryDocument {
            overrides: pairs(fast),
            report: None,
            error: None,
            score: None,
            trade_size: None,
        })
        .into();
    let features =
        [FEATURE_PARAMSCAN_PROFILE_SUMMARY, FEATURE_RUN_CURVE].map(str::to_string).to_vec();
    let (address, sent, peer) = spawn_fake_peer(features, move |request| match request {
        Request::Summarized(inner) => match &**inner {
            Request::RunParamscanProfile { .. } => {
                let first = ParamscanRowsPageWire::of(&held, 0, 0).expect("one name list");
                Some(Response::ParamscanProfileSummary(Box::new(ParamscanProfileSummaryWire {
                    run: "a-1".to_string(),
                    saved_run: String::new(),
                    total: first.total,
                    page_size: first.page_size,
                    axes: first.axes,
                    rows: first.rows,
                    rank_by: "sharpe".to_string(),
                    summary: None,
                    account_currency: None,
                    engine: Default::default(),
                    strategy_file: "trend/momentum.rs".to_string(),
                    strategy_sha256: String::new(),
                    strategy_sdk: None,
                    data_warnings: Vec::new(),
                    strategy_failures: Default::default(),
                    answered_from_saved_run: String::new(),
                    overfit: None,
                })))
            }
            Request::RunBacktest(_) => Some(Response::RunSummary(Box::default())),
            _ => None,
        },
        _ => None,
    });
    let spec = StrategySpec::File {
        file: "trend/momentum.rs".to_string(),
        params: Params::new(),
        sdk: None,
    };
    let slice = DataSlice::bars(
        "binance",
        "BTCUSDT",
        "1h",
        TimestampRange { start: Some(0), end: Some(1) },
    );
    let grid = vec![
        ("fast".to_string(), vec![ParamValue::Int(5), ParamValue::Int(6)]),
        ("slow".to_string(), vec![ParamValue::Int(20)]),
    ];
    let (price, _prices) = std::sync::mpsc::channel();
    let engine = StudioRunSettings::default();
    let dial = vike_client::resolved::hub_dial(&address.to_string(), None);
    let answer = spawn_backtesthub_sweep(dial, None, spec, slice, grid, engine, false, price)
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the scan answers");
    let sweep = answer.expect("the scan and its best point ran");
    assert_eq!(sweep.axes, ["fast", "slow"], "the scan names its points once");
    assert_eq!(sweep.best.as_ref().and_then(|best| best.point), Some(0));
    let sent = sent.recv_timeout(std::time::Duration::from_secs(30)).expect("what arrived");
    peer.join().expect("the fake peer ends");
    let runs: Vec<&str> = sent
        .iter()
        .filter_map(|request| match request {
            Request::Summarized(inner) => match &**inner {
                Request::RunParamscanProfile { profile_toml, .. }
                | Request::RunBacktest(profile_toml) => Some(profile_toml.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let [search, best] = runs[..] else { panic!("the search, then its best point: {sent:?}") };
    let expected = point_profile(search, &pairs(5)).expect("the best point's profile");
    assert_eq!(best, expected, "the best point's profile is the one its named overrides make");
}
