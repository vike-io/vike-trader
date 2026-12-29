use crate::proto::*;
use vike_hub_protocol::access::{ROLES, Role, role_may};
use vike_hub_protocol::auth::{Scope, VerbScope, scope_admits};
use vike_hub_protocol::conn::ReplyWait;
use vike_hub_protocol::plane::Plane;

/// ⚠ THE THREE CLASSIFIERS, asserted rather than trusted to the compiler. Each of them is
/// exhaustive, so a missing arm is a build failure — but WHICH arm was chosen is a judgement,
/// and these are the judgements: a study WRITES a run directory on the backend (Control, which
/// `crates/vike-trader/src/cmd/research/study.rs`'s connect already negotiates under), and it names itself in a
/// refusal.
#[test]
fn the_study_verb_is_control_scoped() {
    let r = Request::RunStudy(Box::new(StudyRunRequestWire {
        study: "cohort".to_string(),
        recipe_toml: String::new(),
        from: "1".to_string(),
        to: "2".to_string(),
        ..StudyRunRequestWire::default()
    }));
    assert_eq!(request_kind(&r), "RunStudy");
    assert_eq!(required_scope(&r), VerbScope::Write);
}

/// The variant each request maps to, through a match with NO `_` arm — so a new verb fails to
/// COMPILE here until it is given a row, and then fails
/// [`every_verb_names_itself_by_its_wire_tag`] until it is given a sample.
fn variant_index(r: &Request) -> usize {
    match r {
        Request::Ping => 0,
        Request::RunBacktest(_) => 1,
        Request::RunParamscanProfile { .. } => 2,
        Request::RunWalkforwardProfile { .. } => 3,
        Request::RunStudy(_) => 4,
        Request::ListStrategies => 5,
        Request::ListStrategyFiles => 6,
        Request::ReadStrategyFile { .. } => 7,
        Request::SaveStrategyFile { .. } => 8,
        Request::BuildStrategyFile { .. } => 9,
        Request::Summarized(_) => 10,
        Request::ReadTrades { .. } => 11,
        Request::ReadCurve { .. } => 12,
        Request::ListStudies => 13,
        Request::ListRuns { .. } => 14,
        Request::ReadRunArtifact { .. } => 15,
        Request::ListSdks => 16,
        Request::ReadSdkFile { .. } => 17,
        Request::ReadParamscanRows { .. } => 18,
        Request::Fresh(_) => 19,
        Request::CheckRhai { .. } => 20,
        Request::StrategyCatalog => 21,
        Request::Status => 22,
        Request::SubmitJob(_) => 23,
        Request::JobStatus { .. } => 24,
        Request::JobResult { .. } => 25,
        Request::CancelJob { .. } => 26,
        Request::MigrateStrategyFile { .. } => 27,
        Request::TagRun { .. } => 28,
        Request::ListPrunableRuns => 29,
        Request::Quota => 30,
        Request::PriceRun(_) => 31,
        Request::HomeFile(_) => 32,
    }
}

/// How many [`Request`] variants [`variant_index`] numbers.
const REQUEST_VARIANTS: usize = 33;

/// One sample of EVERY [`Request`] variant.
fn one_of_every_request() -> Vec<Request> {
    vec![
        Request::Ping,
        Request::RunBacktest(String::new()),
        Request::RunParamscanProfile { profile_toml: String::new(), rank_by: None, search: None },
        Request::RunWalkforwardProfile { profile_toml: String::new() },
        Request::RunStudy(Box::new(StudyRunRequestWire {
            study: "cohort".to_string(),
            recipe_toml: String::new(),
            from: "1".to_string(),
            to: "2".to_string(),
            ..StudyRunRequestWire::default()
        })),
        Request::ListStrategies,
        Request::ListStrategyFiles,
        Request::ReadStrategyFile { file: "trend/momentum.rs".to_string() },
        Request::SaveStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! x\n".to_string(),
            confirm_live: false,
        },
        Request::BuildStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! x\n".to_string(),
            sdk: None,
            migrate: false,
        },
        Request::MigrateStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! x\n".to_string(),
            to: Some(7),
        },
        Request::Summarized(Box::new(Request::RunWalkforwardProfile {
            profile_toml: String::new(),
        })),
        Request::ReadTrades { run: "a-1".to_string(), point: None, page: 0, page_size: 200 },
        Request::ReadCurve { run: "a-1".to_string(), page: 0, page_size: 100_000 },
        Request::ListStudies,
        Request::ListRuns {
            page: 0,
            page_size: 200,
            whole: false,
            filter: Default::default(),
            sort: Default::default(),
        },
        Request::ReadRunArtifact {
            run_id: "1763424000-1".to_string(),
            file: "fold_scores.csv".to_string(),
            offset: 0,
            length: 0,
        },
        Request::ListSdks,
        Request::ReadSdkFile {
            sdk: "sdk-3".to_string(),
            // Two literals: xtask's read-as-text scan (`SOURCES_READ_AS_TEXT`) would take one for a read.
            path: concat!("crates", "/vike-tactics/src/lib.rs").to_string(),
        },
        Request::ReadParamscanRows { run: "a-1".to_string(), page: 1, page_size: 1000 },
        Request::Fresh(Box::new(Request::RunBacktest(String::new()))),
        Request::CheckRhai { script: "fn on_bar() {}".to_string(), file: None },
        Request::StrategyCatalog,
        Request::Status,
        Request::SubmitJob(Box::new(Request::RunBacktest(String::new()))),
        Request::JobStatus { job: "1763424000-1".to_string() },
        Request::JobResult { job: "1763424000-1".to_string() },
        Request::CancelJob { job: "1763424000-1".to_string() },
        Request::TagRun {
            run_id: "1763424000-1".to_string(),
            add: vec!["ci".to_string()],
            note: None,
            mark: Some("baseline/momentum".to_string()),
        },
        Request::ListPrunableRuns,
        Request::Quota,
        Request::PriceRun(Box::new(Request::RunBacktest(String::new()))),
        Request::HomeFile(crate::home_files::HomeFileRequest::Read {
            path: "indicators/band.rhai".to_string(),
        }),
    ]
}

/// **A run's price is asked by whoever may run it** (the research-cloud plan's row 4.7): its scope and role row are
/// the run's it wraps, it runs nothing (no job), and it waits bounded whatever run it wraps.
#[test]
fn a_price_is_classified_as_the_run_it_wraps_and_waits_bounded() {
    for inner in one_of_every_request() {
        let price = Request::PriceRun(Box::new(inner.clone()));
        assert_eq!(required_scope(&price), required_scope(&inner), "{inner:?}");
        let (asked, run) = (command_roles(&price), command_roles(&inner));
        // Who may ask is the run's; a price runs nothing, so it changes nothing whatever it wraps.
        assert_eq!((asked.least, asked.backtester), (run.least, run.backtester), "{inner:?}");
        assert!(!asked.writes, "{inner:?}");
        assert_eq!(reply_wait(&price), ReplyWait::Bounded, "{inner:?}");
        assert!(!is_run(&price), "{inner:?}");
    }
    let backtest = Request::PriceRun(Box::new(Request::RunBacktest(String::new())));
    assert!(role_may(Role::Backtester, command_roles(&backtest)), "a backtester asks a price");
}

/// A summarized run, and a run asked fresh, take the scope and the reply wait of the run they wrap, whatever that is.
#[test]
fn a_summarized_run_is_classified_as_the_run_it_wraps() {
    for inner in one_of_every_request() {
        let summarized = Request::Summarized(Box::new(inner.clone()));
        for wrapped in [summarized, Request::Fresh(Box::new(inner.clone()))] {
            assert_eq!(required_scope(&wrapped), required_scope(&inner), "{inner:?}");
            assert_eq!(reply_wait(&wrapped), reply_wait(&inner), "{inner:?}");
        }
    }
}

/// Which requests the backtesthub may answer from a saved run (decision 0078's amendment of 2026-11-20): a profile's
/// three run verbs, plain or summarized, nothing else.
#[test]
fn only_the_run_verbs_may_be_answered_from_a_saved_run() {
    let answerable: Vec<&str> = one_of_every_request()
        .iter()
        .filter(|r| may_answer_from_saved(r))
        .map(request_kind)
        .collect();
    // The sample `Summarized` wraps a `RunWalkforwardProfile`; `Fresh` itself is never answerable (the server unwraps
    // it first).
    assert_eq!(
        answerable,
        ["RunBacktest", "RunParamscanProfile", "RunWalkforwardProfile", "Summarized"]
    );
    let not_a_run = Request::Summarized(Box::new(Request::ListStrategies));
    assert!(!may_answer_from_saved(&not_a_run), "a wrapper around no run");
}

/// **What a job is** (decision 0078's amendment of 2026-12-10): the seven run verbs, summarized or asked fresh; never
/// a read, a file write, a Build or a job verb itself.
#[test]
fn only_a_run_verb_is_a_job() {
    let runs: Vec<&str> =
        one_of_every_request().iter().filter(|r| is_run(r)).map(request_kind).collect();
    // The samples `Summarized` and `Fresh` wrap a profile run; `SubmitJob` is not submitted again.
    assert_eq!(
        runs,
        [
            "RunBacktest",
            "RunParamscanProfile",
            "RunWalkforwardProfile",
            "RunStudy",
            "Summarized",
            "Fresh",
        ]
    );
}

/// A request's WIRE TAG, read off its encoding — the externally-tagged key, or the bare string of a
/// unit variant.
fn wire_tag(r: &Request) -> String {
    match serde_json::to_value(r).expect("every request encodes") {
        serde_json::Value::String(s) => s,
        serde_json::Value::Object(m) => {
            assert_eq!(m.len(), 1, "an externally-tagged request has ONE outer key: {m:?}");
            m.keys().next().expect("one key").clone()
        }
        other => panic!("a request encoded as neither a tag nor a tagged object: {other}"),
    }
}

/// ⚠ **A NEW VERB CANNOT BE MISSED.** [`variant_index`] has no `_` arm, so a variant added to
/// [`Request`] fails to compile until it is numbered; this test then fails until the sample set
/// carries it — and for every sample it holds the exhaustive classifiers to one rule a compiler cannot
/// check: [`request_kind`] names the verb by the tag the WIRE carries, the one an operator can grep a
/// capture for.
#[test]
fn every_verb_names_itself_by_its_wire_tag() {
    let samples = one_of_every_request();
    let mut seen = [false; REQUEST_VARIANTS];
    for r in &samples {
        let i = variant_index(r);
        assert!(i < REQUEST_VARIANTS, "REQUEST_VARIANTS is stale: {r:?} maps to {i}");
        seen[i] = true;
        assert_eq!(request_kind(r), wire_tag(r), "request_kind must name the WIRE tag: {r:?}");
        // Exhaustive and total: neither may panic on any variant.
        let _ = (required_scope(r), reply_wait(r));
    }
    let missing: Vec<usize> = (0..REQUEST_VARIANTS).filter(|i| !seen[*i]).collect();
    assert!(missing.is_empty(), "variant indices with no sample: {missing:?}");
}

/// The tags serde itself says this enum has, off the `expected one of ...` list of an unknown tag. That
/// list is what a daemon of this plane refuses a frame with, so reading it here means the test sees the
/// enum the wire sees, and no sample list can go stale.
fn the_enums_own_tags() -> Vec<String> {
    let err = serde_json::from_str::<Request>(r#""__no_such_verb__""#)
        .expect_err("an unknown tag does not decode")
        .to_string();
    assert!(err.contains("unknown variant `__no_such_verb__`"), "{err}");
    let list = err.split("expected one of").nth(1).expect("serde lists the variants");
    list.split('`').skip(1).step_by(2).map(str::to_string).collect()
}

/// ⚠ **THE WRONG-PLANE REFUSAL STANDS ON THIS.** The DATA daemon names a verb of this plane only if the
/// tag is on `vike_hub_protocol::plane`'s roster, and that roster cannot name this enum's variants by
/// itself. So: this enum's tags are exactly that roster plus `Ping` and `Status`, which both daemons serve (the
/// handshake frames are `vike_hub_protocol::handshake`'s, in no daemon's enum). A verb added here without its row
/// would be answered `undecodable` by the other daemon, a parse failure where an operator is owed the address.
#[test]
fn this_enum_is_the_backtest_planes_roster_and_the_shared_frames() {
    let mut own = the_enums_own_tags();
    own.sort();
    let mut roster: Vec<String> = Plane::Backtest.verbs().iter().map(|v| v.to_string()).collect();
    roster.push("Ping".to_string());
    roster.push("Status".to_string());
    roster.sort();
    assert_eq!(own, roster);
}

/// ⚠ WHAT SERDE DOES WITH A VERB OF THE OTHER PLANE, the fact the refusal is built on: it is an `Err`
/// naming the tag, for a unit tag and a tagged object alike, never a panic and never a default.
#[test]
fn a_verb_of_the_other_plane_does_not_decode_here() {
    for body in [&br#""Inventory""#[..], br#"{"LoadBars":{"venue":"x"}}"#] {
        let err = serde_json::from_slice::<Request>(body).expect_err("not this enum's").to_string();
        assert!(err.contains("unknown variant"), "{err}");
    }
    assert_eq!(
        vike_hub_protocol::plane::foreign_verb(br#""Inventory""#, Plane::Backtest),
        Some("Inventory")
    );
}

/// ⚠ **A RETIRED VERB does not decode either, and the daemon's refusal is built on that** (the research-cloud plan's
/// row 5.4): each of `vike_hub_protocol::plane`'s retired backtest verbs is no tag of this enum, so an older Studio's
/// frame naming one, bare or inside `Summarized`, reaches the decode's `Err` arm, where the daemon names it.
#[test]
fn a_retired_verb_does_not_decode_here_and_is_named() {
    let own = the_enums_own_tags();
    for verb in vike_hub_protocol::plane::RETIRED_BACKTEST_VERBS {
        assert!(!own.iter().any(|tag| tag == verb), "{verb} is retired yet still a tag");
        let bare = format!(r#"{{"{verb}":{{}}}}"#);
        let wrapped = format!(r#"{{"Summarized":{{"{verb}":{{"spec":{{"Rhai":"x"}}}}}}}}"#);
        for body in [bare, wrapped] {
            assert!(serde_json::from_str::<Request>(&body).is_err(), "{body}");
            assert_eq!(
                vike_hub_protocol::plane::retired_verb(body.as_bytes()),
                Some(*verb),
                "{body}"
            );
        }
    }
}

/// ⚠ WHICH VERBS WAIT UNBOUNDED, pinned verb by verb over the full sample set: [`reply_wait`] is
/// exhaustive, so a new verb cannot compile without a class, but WHICH class it got is a judgement. A
/// verb moved INTO `Unbounded` parks its caller on a dead link; one moved OUT clips a live run at 300 s.
#[test]
fn only_the_client_sized_verbs_wait_unbounded() {
    let unbounded = [
        "RunBacktest",
        "RunParamscanProfile",
        "RunWalkforwardProfile",
        "RunStudy",
        "BuildStrategyFile",
        "MigrateStrategyFile",
        // The sample wraps a `RunWalkforwardProfile`.
        "Summarized",
        // The sample wraps a `RunBacktest`.
        "Fresh",
    ];
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        let expected = match kind {
            k if unbounded.contains(&k) => ReplyWait::Unbounded,
            // A job's answer comes after progress frames; its submit, status and cancel are answered at once.
            "JobResult" => ReplyWait::Progress,
            _ => ReplyWait::Bounded,
        };
        assert_eq!(reply_wait(&r), expected, "{kind}");
    }
}

/// **Who may call each verb, per authenticated scope**: every verb of the sample set against every
/// `Scope`. `Scope::Trade` sends nothing here and `Scope::Account` sends nothing.
#[test]
fn who_may_call_each_verb_is_pinned_per_scope() {
    // `request_kind`'s WIRE names.
    const WRITE: [&str; 23] = [
        "RunBacktest",
        "RunParamscanProfile",
        "RunWalkforwardProfile",
        "RunStudy",
        "SaveStrategyFile",
        "BuildStrategyFile",
        "MigrateStrategyFile",
        // The sample wraps a `RunWalkforwardProfile`.
        "Summarized",
        "ReadTrades",
        "ReadCurve",
        "ReadParamscanRows",
        // A saved run's list and its files; the study LIST is Read (it describes a folder).
        "ListRuns",
        "ReadRunArtifact",
        // The sample wraps a `RunBacktest`.
        "Fresh",
        // A script's top level runs on the server; the catalogue beside it is Read.
        "CheckRhai",
        // The sample submits a `RunBacktest`; a job is read back and stopped by a client that may run one.
        "SubmitJob",
        "JobStatus",
        "JobResult",
        "CancelJob",
        // A saved run's tag and mark are a write; what the retention would remove is read as the run list is.
        "TagRun",
        "ListPrunableRuns",
        // The sample prices a `RunBacktest`: only a client that may run it asks what it costs.
        "PriceRun",
        // The home file service, every operation (a read reaches saved runs).
        "HomeFile",
    ];
    let kinds: Vec<&str> = one_of_every_request().iter().map(request_kind).collect();
    for w in WRITE {
        assert!(kinds.contains(&w), "the sample set lacks the Write verb {w}");
    }
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        let callers: &[Scope] = match kind {
            k if WRITE.contains(&k) => &[Scope::Write],
            _ => &[Scope::Read, Scope::Write],
        };
        for authed in [Scope::Read, Scope::Write, Scope::Account, Scope::Trade] {
            let admitted = scope_admits(authed, required_scope(&r));
            assert_eq!(admitted, callers.contains(&authed), "{authed:?} {kind}");
        }
    }
}

/// **The command table, role by role, as the owner's verb table says** (decision 0288's amendment of 2026-12-10):
/// `reader` sends the Read verbs, and `backtester`, `trader` and `admin` every verb: the three the table closed to
/// `backtester` (the Studio's whole runs) are retired (the research-cloud plan's row 5.4), a wrapper as the run it
/// wraps.
#[test]
fn each_role_is_admitted_exactly_as_the_verb_table_says() {
    // `request_kind`'s names.
    const READER: [&str; 10] = [
        "Ping",
        "ListStrategies",
        "ListStrategyFiles",
        "ReadStrategyFile",
        "ListStudies",
        "ListSdks",
        "ReadSdkFile",
        "StrategyCatalog",
        "Status",
        // The caller's own runs left (the cloud plan's row 4.6).
        "Quota",
    ];
    let every = one_of_every_request();
    let kinds: Vec<&str> = every.iter().map(request_kind).collect();
    for kind in &READER {
        assert!(kinds.contains(kind), "the sample set lacks {kind}");
    }
    for request in &every {
        let (kind, row) = (request_kind(request), command_roles(request));
        for role in ROLES {
            let want = match role {
                Role::Reader => READER.contains(&kind),
                Role::Backtester | Role::Trader | Role::Admin => true,
            };
            assert_eq!(role_may(role, row), want, "{role} {kind}");
        }
    }
    let open: std::collections::BTreeSet<&str> = every
        .iter()
        .filter(|r| role_may(Role::Backtester, command_roles(r)))
        .map(request_kind)
        .collect();
    assert_eq!(open.len(), REQUEST_VARIANTS);
    let summarized_backtest = Request::Summarized(Box::new(Request::RunBacktest(String::new())));
    assert!(role_may(Role::Backtester, command_roles(&summarized_backtest)), "as the run it wraps");
    // Every run is open to `backtester` since row 5.4 retired the Studio's closed ones: a submit is the run it wraps.
    let submitted = Request::SubmitJob(Box::new(Request::RunBacktest(String::new())));
    assert!(role_may(Role::Backtester, command_roles(&submitted)), "a submit is the run it wraps");
}

/// **What each verb DOES** (`CommandRoles::writes`, what the daemon records in the activity journal: the research-cloud
/// plan's row 11.1): a run (plain, summarized, fresh or submitted), a study, a save, a build, a job's cancel and a tag.
/// Never a read, a list, a check, a job's state or answer (polled), nor a migrate answered and not saved.
#[test]
fn only_the_verbs_that_change_something_write() {
    const WRITES: [&str; 11] = [
        "RunBacktest",
        "RunParamscanProfile",
        "RunWalkforwardProfile",
        "RunStudy",
        "SaveStrategyFile",
        "BuildStrategyFile",
        "Summarized",
        "Fresh",
        "SubmitJob",
        "CancelJob",
        "TagRun",
    ];
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        assert_eq!(command_roles(&r).writes, WRITES.contains(&kind), "{kind}");
    }
    // `HomeFile` is one verb: its sample reads; a save and a delete change the home.
    use crate::home_files::HomeFileRequest;
    let path = "indicators/band.rhai".to_string();
    for op in [
        HomeFileRequest::Save { path: path.clone(), text: String::new(), confirm_live: false },
        HomeFileRequest::Delete { path, confirm_live: false },
    ] {
        assert!(
            command_roles(&Request::HomeFile(op)).writes,
            "a home file's save and delete write"
        );
    }
}
