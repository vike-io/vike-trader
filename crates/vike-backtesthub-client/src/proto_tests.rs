use std::io::Cursor;

use super::*;
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_model::run_request::search_methods::{DEFAULT_SEARCH_METHOD, SEARCH_METHODS};

/// A summarized `RunBacktest`'s WHOLE answer, `RunResult`, survives `write_frame` -> `read_frame` over an in-memory
/// buffer with its embedded [`TradingRecordWire`] (the sandboxed child's pipe and every summarizer read it so).
#[test]
fn a_run_result_survives_the_frame_codec() {
    let result = TradingRecordWire {
        strategy_file: "drafts/0123456789abcdef.rhai".to_string(),
        strategy_sha256: String::new(),
        trade_size: None,
        equity_curve: vec![1000.0, 1010.0],
        equity_timestamp: vec![1, 2],
        final_equity: 1010.0,
        n_trades: 0,
        per_symbol_pnl: vec![],
        trades: vec![],
        stale_deferrals: 0,
        session_deferrals: 0,
        cost_model: None,
        data_warnings: Vec::new(),
        funding_paid: 0.0,
        settle_price: None,
        refused_orders: Vec::new(),
    };
    let mut buffer: Vec<u8> = Vec::new();
    write_frame(&mut buffer, &Response::RunResult(Box::new(result.clone()))).unwrap();
    match read_frame::<_, Response>(&mut Cursor::new(buffer)).unwrap() {
        Response::RunResult(got) => assert_eq!(*got, result),
        other => panic!("expected RunResult, got {other:?}"),
    }
}

/// The v7 PROFILE-shaped sweep / walk-forward verbs and their JSON-text answers survive
/// `write_frame` -> `read_frame` — the profile TOML crosses VERBATIM (byte-for-byte the text the
/// client read off disk), which is the whole point of the verb.
#[test]
fn profile_sweep_and_walkforward_survive_the_frame_codec() {
    const PROFILE: &str = "[data]\nvenue = \"binance\"\n\n[paramscan]\nfast = [5, 10]\n";

    let mut buffer: Vec<u8> = Vec::new();
    write_frame(
        &mut buffer,
        &Request::RunParamscanProfile {
            profile_toml: PROFILE.to_string(),
            rank_by: Some("max_dd".to_string()),
            search: None,
        },
    )
    .unwrap();
    write_frame(&mut buffer, &Request::RunWalkforwardProfile { profile_toml: PROFILE.to_string() })
        .unwrap();
    let search = vike_analytics::paramscan::ParamscanReport {
        rows: Vec::new(),
        rank_by: vike_analytics::paramscan::RankBy::Objective("multi".to_string()),
        summary: Some("grid: 2 points".to_string()),
        account_currency: None,
        engine: Default::default(),
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        overfit: None,
    };
    let search = crate::report::ReportKindWire::Paramscan(Box::new(search)).into_report();
    // An empty run's results (NaN where it measured nothing): a JSON frame reads its `null`s back as NaN.
    let walk = vike_analytics::walkforward::WalkforwardResults {
        steps: Vec::new(),
        overall: vike_analytics::results::TradingResults::from_record(
            None,
            &vike_analytics::TradingRecord::default(),
            252.0,
        ),
        equity_curve: vec![10_000.0, 10_010.5],
        equity_timestamp: Vec::new(),
        profitable_step_share: 1.0,
        account_currency: None,
        engine: Default::default(),
    };
    let walk = crate::report::ReportKindWire::Walkforward(Box::new(walk)).into_report();
    write_frame(&mut buffer, &Response::ParamscanReport(search.clone())).unwrap();
    write_frame(&mut buffer, &Response::WalkforwardReport(walk.clone())).unwrap();

    let mut cursor = Cursor::new(buffer);
    match read_frame::<_, Request>(&mut cursor).unwrap() {
        Request::RunParamscanProfile { profile_toml, rank_by, search } => {
            assert_eq!(profile_toml, PROFILE, "the profile TOML crosses verbatim");
            assert_eq!(rank_by.as_deref(), Some("max_dd"));
            assert!(search.is_none(), "an unselected search is absent, not an empty struct");
        }
        other => panic!("expected RunParamscanProfile, got {other:?}"),
    }
    match read_frame::<_, Request>(&mut cursor).unwrap() {
        Request::RunWalkforwardProfile { profile_toml } => assert_eq!(profile_toml, PROFILE),
        other => panic!("expected RunWalkforwardProfile, got {other:?}"),
    }
    match read_frame::<_, Response>(&mut cursor).unwrap() {
        Response::ParamscanReport(report) => assert_eq!(report, search),
        other => panic!("expected ParamscanReport, got {other:?}"),
    }
    match read_frame::<_, Response>(&mut cursor).unwrap() {
        Response::WalkforwardReport(report) => {
            assert_eq!(report.whole_text().unwrap(), walk.whole_text().unwrap());
        }
        other => panic!("expected WalkforwardReport, got {other:?}"),
    }
}

/// A v7 frame that OMITS `search` still decodes — the `#[serde(default)]` contract the v6
/// `params` field and the `rank_by` field both already have. This is the OLD-CLIENT /
/// NEW-SERVER direction, and it is the half a version bump would have broken.
#[test]
fn profile_sweep_without_search_decodes_as_none() {
    let body = br#"{"RunParamscanProfile":{"profile_toml":"[data]\n"}}"#;
    match serde_json::from_slice::<Request>(body).expect("must decode without search") {
        Request::RunParamscanProfile { search, rank_by, .. } => {
            assert!(search.is_none(), "absent search -> None");
            assert!(rank_by.is_none(), "absent rank_by is unchanged");
        }
        other => panic!("expected RunParamscanProfile, got {other:?}"),
    }
}

/// The selector survives `write_frame` -> `read_frame` with every field populated, and the
/// values cross as the TOKENS the operator typed — the server's parser is the one authority
/// for what `"128"` means, so nothing is re-typed on the way.
#[test]
fn a_search_selector_survives_the_frame_codec() {
    let search = SearchSelectionWire {
        optimizer: Some("tpe".to_string()),
        euler_depth: None,
        trials: Some("128".to_string()),
        seed: Some("7".to_string()),
    };
    let mut buffer: Vec<u8> = Vec::new();
    write_frame(
        &mut buffer,
        &Request::RunParamscanProfile {
            profile_toml: "[paramscan]\nfast = [5, 10]\n".to_string(),
            rank_by: Some("multi".to_string()),
            search: Some(search.clone()),
        },
    )
    .unwrap();
    let mut cursor = Cursor::new(buffer);
    match read_frame::<_, Request>(&mut cursor).unwrap() {
        Request::RunParamscanProfile { search: got, rank_by, .. } => {
            assert_eq!(got.as_ref(), Some(&search));
            assert_eq!(rank_by.as_deref(), Some("multi"));
        }
        other => panic!("expected RunParamscanProfile, got {other:?}"),
    }
}

/// ⚠ THE PREDICATE THE CLIENT REFUSES ON. An explicit `grid` needs no capability — an old
/// daemon that drops the field runs the grid, which is exactly what was asked, so refusing it
/// would be a false refusal. Everything else would be SILENTLY DOWNGRADED and must not be sent.
#[test]
fn only_a_selector_an_old_daemon_would_change_needs_the_capability() {
    let grid = SearchSelectionWire {
        optimizer: Some("grid".to_string()),
        ..SearchSelectionWire::default()
    };
    assert!(!grid.needs_capability(), "an explicit grid is what an old daemon would run anyway");
    assert!(
        !SearchSelectionWire::default().needs_capability(),
        "an empty selector asks for nothing"
    );
    for (label, w) in [
        (
            "a method",
            SearchSelectionWire {
                optimizer: Some("tpe".to_string()),
                ..SearchSelectionWire::default()
            },
        ),
        (
            "a budget",
            SearchSelectionWire { trials: Some("8".to_string()), ..SearchSelectionWire::default() },
        ),
        (
            "a seed",
            SearchSelectionWire { seed: Some("7".to_string()), ..SearchSelectionWire::default() },
        ),
        (
            "a depth",
            SearchSelectionWire {
                euler_depth: Some("2".to_string()),
                ..SearchSelectionWire::default()
            },
        ),
    ] {
        assert!(w.needs_capability(), "{label} would be silently dropped by an old daemon");
    }
    // ⚠ A knob under the GRID needs it too: the refusal it must produce
    // (`--trials is a tpe or genetic flag`) is one an old daemon cannot produce at all — it
    // drops the field and reports success.
    let mixed = SearchSelectionWire {
        optimizer: Some("grid".to_string()),
        trials: Some("8".to_string()),
        ..SearchSelectionWire::default()
    };
    assert!(mixed.needs_capability(), "a knob under grid must reach a daemon that can refuse it");
}

/// An EMPTY selector is the shape a caller must send as `None` — the property that keeps an
/// ordinary grid frame byte-identical to the one shipped before this field existed.
#[test]
fn an_empty_selector_is_empty_and_a_written_one_is_not() {
    assert!(SearchSelectionWire::default().is_empty());
    assert!(
        !SearchSelectionWire { seed: Some("0".to_string()), ..SearchSelectionWire::default() }
            .is_empty()
    );
}

/// The roster is a CONST, not a literal, and `DEFAULT_SEARCH_METHOD` is a member of it — the
/// §15.1 one-roster gate's anchor leg. Every other surface's leg is in its own crate.
#[test]
fn the_default_search_method_is_in_the_roster() {
    assert!(SEARCH_METHODS.contains(&DEFAULT_SEARCH_METHOD), "{SEARCH_METHODS:?}");
    assert_eq!(SEARCH_METHODS[0], DEFAULT_SEARCH_METHOD, "the default is the first row");
}

/// ⚠ PIN, written BEFORE the roster moved to `vike_model::run_request::search_methods`: the four
/// method names, their ORDER and the default are spelled as LITERALS here, and so is the JSON a
/// `SearchSelectionWire` naming each one puts on the wire. The const moved; none of these bytes may.
#[test]
fn the_search_method_roster_and_the_wire_bytes_it_rides_are_pinned() {
    assert_eq!(SEARCH_METHODS, ["grid", "euler", "tpe", "genetic"], "names AND order");
    assert_eq!(DEFAULT_SEARCH_METHOD, "grid");
    for (i, name) in ["grid", "euler", "tpe", "genetic"].into_iter().enumerate() {
        let search = SearchSelectionWire {
            optimizer: Some(name.to_string()),
            ..SearchSelectionWire::default()
        };
        let json = serde_json::to_string(&search).unwrap();
        assert_eq!(
            json,
            format!(r#"{{"optimizer":"{name}","euler_depth":null,"trials":null,"seed":null}}"#)
        );
        assert_eq!(SEARCH_METHODS[i], name);
        // The capability predicate keys on the default: only an explicit `grid` asks for nothing.
        assert_eq!(search.needs_capability(), name != "grid", "{name}");
    }
}

/// The study request survives `write_frame` -> `read_frame` with its recipe TEXT intact — the
/// property `vike-trader study` was built on: a PATH would be resolved against the BACKEND's
/// filesystem, so the recipe an author is editing would be invisible to the run they started.
#[test]
fn a_study_request_survives_the_frame_codec() {
    let study = StudyRunRequestWire {
        study: "cohort".to_string(),
        recipe_toml: "[learner]\nnum_iterations = 400\n".to_string(),
        from: "2026-04-07T05".to_string(),
        to: "1785906000".to_string(),
        ..StudyRunRequestWire::default()
    };
    let mut buffer: Vec<u8> = Vec::new();
    write_frame(&mut buffer, &Request::RunStudy(Box::new(study.clone()))).unwrap();
    let mut cursor = Cursor::new(buffer);
    match read_frame::<_, Request>(&mut cursor).unwrap() {
        Request::RunStudy(got) => assert_eq!(*got, study),
        other => panic!("expected RunStudy, got {other:?}"),
    }
}

/// `RunParamscanProfile` without the optional `rank_by` key still decodes (as `None` ⇒ the server's
/// `sharpe` default) — the same `#[serde(default)]` contract the v6 `params` field has.
#[test]
fn profile_sweep_without_rank_by_decodes_as_none() {
    let body = br#"{"RunParamscanProfile":{"profile_toml":"[data]\n"}}"#;
    match serde_json::from_slice::<Request>(body).expect("must decode without rank_by") {
        Request::RunParamscanProfile { rank_by, .. } => assert!(rank_by.is_none()),
        other => panic!("expected RunParamscanProfile, got {other:?}"),
    }
}

/// The `ListStrategies` request (a unit verb) and `Strategies` response survive
/// `write_frame` -> `read_frame` over an in-memory buffer — the roster list round-trips.
#[test]
fn list_strategies_and_strategies_survive_the_frame_codec() {
    let roster = vec!["buy_hold".to_string(), "grid".to_string()];
    let mut buffer: Vec<u8> = Vec::new();
    write_frame(&mut buffer, &Request::ListStrategies).unwrap();
    write_frame(&mut buffer, &Response::Strategies(roster.clone())).unwrap();

    let mut cursor = Cursor::new(buffer);
    match read_frame::<_, Request>(&mut cursor).unwrap() {
        Request::ListStrategies => {}
        other => panic!("expected ListStrategies, got {other:?}"),
    }
    match read_frame::<_, Response>(&mut cursor).unwrap() {
        Response::Strategies(got) => assert_eq!(got, roster),
        other => panic!("expected Strategies, got {other:?}"),
    }
}

/// A backtest daemon that answers the handshake with `server` is refused by this client, naming both numbers,
/// never at a decode later.
fn refused_at_the_handshake(server: u32) -> vike_hub_protocol::call::HubCallError {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().expect("accept");
        let _hello: HandshakeFrame = read_frame(&mut s).expect("Hello");
        let features = vec![vike_hub_protocol::plane::BACKTEST_PLANE_SENTINEL.to_string()];
        let welcome =
            HandshakeReply::Welcome { proto_version: server, features, nonce: None, catalog: None };
        write_frame(&mut s, &welcome).expect("Welcome");
    });
    let Err(err) = crate::client::BacktesthubClient::connect(addr) else {
        panic!("a v{server} daemon must be refused")
    };
    assert!(matches!(err, vike_hub_protocol::call::HubCallError::Protocol(_)), "{err:?}");
    err
}

/// The P4.5c renames changed this wire's bytes, so the version stepped 7 -> 8: a daemon from before
/// them is refused at the handshake, naming both numbers.
#[test]
fn a_daemon_from_before_the_phase_four_renames_is_refused_at_the_handshake() {
    let err = refused_at_the_handshake(7);
    assert!(err.to_string().contains("client speaks 14, server speaks 7"), "{err}");
}

/// The walk-forward results changed this wire's bytes (package 2 step 4: `steps` and `overall`
/// where `windows` and four numbers stood), so the version stepped 8 -> 9: a daemon from before
/// them, which would answer a walk this client cannot decode, is refused at the handshake.
#[test]
fn a_daemon_from_before_the_walkforward_results_is_refused_at_the_handshake() {
    let err = refused_at_the_handshake(8);
    assert!(err.to_string().contains("client speaks 14, server speaks 8"), "{err}");
}

/// The typed backtest plane changed this wire's bytes (a summary's notes as ids, its rows gone, its refused rows one
/// list, a stamp's `not_modelled` ids), so the version stepped 9 -> 10: a daemon from before, which would answer a
/// summary this client cannot decode, is refused at the handshake, by name.
#[test]
fn a_daemon_from_before_the_typed_backtest_plane_is_refused_at_the_handshake() {
    let err = refused_at_the_handshake(9);
    assert!(err.to_string().contains("client speaks 14, server speaks 9"), "{err}");
}

/// CPU units changed what this wire's fields MEAN (decision 0330: a tariff's runs became units, a quota answer, a
/// run's estimate and the tariff's refusals reshaped), which decision 0112's feature strings do not cover, so the
/// version stepped 10 -> 11: a daemon from before units is refused at the handshake, by name.
#[test]
fn a_daemon_from_before_units_is_refused_at_the_handshake() {
    let err = refused_at_the_handshake(10);
    assert!(err.to_string().contains("client speaks 14, server speaks 10"), "{err}");
}

/// The runs list's numbers changed what `ListRuns` MEANS (decision 0331: a filter an 11 server would drop, `total`
/// after the filter, newest first within a page, `kind` a number), so the version stepped 11 -> 12: a daemon from
/// before is refused at the handshake, by name.
#[test]
fn a_daemon_from_before_the_runs_list_numbers_is_refused_at_the_handshake() {
    let err = refused_at_the_handshake(11);
    assert!(err.to_string().contains("client speaks 14, server speaks 11"), "{err}");
}

/// The trade size became a strategy setting (the trade-size spec of 2026-12-17: a run's `size` a table of one kind,
/// its search axes `size.<kind>`, `[run.sizer]` refused), which a 12 daemon reads as an undeclared key or a bare
/// number, so the version stepped 12 -> 13: a daemon from before is refused at the handshake, by name.
#[test]
fn a_daemon_from_before_the_trade_size_is_refused_at_the_handshake() {
    let err = refused_at_the_handshake(12);
    assert!(err.to_string().contains("client speaks 14, server speaks 12"), "{err}");
}

/// A trade's charge became «commission» (the owner's rule of 2026-12-23): a report's `commissions`, a stamp's
/// `commissions_paid`, `total_commissions`. A body carries its field names, so a 13 daemon's answer has none of these
/// keys, and the version stepped 13 -> 14: a daemon from before is refused at the handshake, by name. Its reverse is
/// `crates/vike-backtesthub/src/backtesthub_server/connection_tests.rs`'s
/// `a_client_from_before_the_commission_names_reads_the_mismatch_by_name`.
#[test]
fn a_daemon_from_before_the_commission_names_is_refused_at_the_handshake() {
    assert_eq!(PROTO_VERSION, 14);
    let err = refused_at_the_handshake(13);
    assert_eq!(
        err.to_string(),
        "backtesthub protocol version mismatch: client speaks 14, server speaks 13"
    );
}

/// **A default `ListRuns` keeps its bytes** (a filter and a sort left out of the frame), and one that asks them
/// carries the kind as its NUMBER and the sort by its name; both read back.
#[test]
fn a_default_runs_request_keeps_its_bytes_and_a_filter_crosses_typed() {
    let plain = Request::ListRuns {
        page: 1,
        page_size: 200,
        whole: false,
        filter: vike_runs::RunFilter::default(),
        sort: vike_runs::RunSort::Newest,
    };
    assert_eq!(
        serde_json::to_string(&plain).unwrap(),
        r#"{"ListRuns":{"page":1,"page_size":200}}"#
    );
    let filtered = Request::ListRuns {
        page: 0,
        page_size: 0,
        whole: false,
        filter: vike_runs::RunFilter {
            kind: Some(vike_runs::RunKind::Walkforward),
            tag: Some("ci".to_string()),
            ..vike_runs::RunFilter::default()
        },
        sort: vike_runs::RunSort::Return,
    };
    let text = serde_json::to_string(&filtered).unwrap();
    assert_eq!(
        text,
        r#"{"ListRuns":{"page":0,"page_size":0,"filter":{"kind":2,"tag":"ci"},"sort":"Return"}}"#
    );
    match serde_json::from_str::<Request>(&text).unwrap() {
        Request::ListRuns { filter, sort, .. } => {
            assert_eq!(
                (filter.kind, sort),
                (Some(vike_runs::RunKind::Walkforward), vike_runs::RunSort::Return)
            );
        }
        other => panic!("expected ListRuns, got {other:?}"),
    }
}
