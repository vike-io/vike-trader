use std::time::Duration;

use super::*;
use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::jobs::Jobs;
use crate::scratch_runs::ScratchRuns;
use vike_backtesthub_client::summary::CURVE_PAGE_SIZE_MAX;
use vike_backtesthub_client::wire_studio::TradingRecordWire;
use vike_data::HistoryStoreMemory;
use vike_hub_protocol::access::LOCAL_USER_ID;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};

/// No strategy file is read by these runs: the profile parse [`summary_terms`] makes needs a folder. As a runs
/// root it holds no run.
fn nowhere() -> &'static Path {
    Path::new(".")
}

/// The strategy folders a summarized run reads a profile's file under: [`nowhere`].
fn no_roots() -> &'static vike_strategy::file::scan::StrategyRoots {
    static NO_ROOTS: std::sync::OnceLock<vike_strategy::file::scan::StrategyRoots> =
        std::sync::OnceLock::new();
    NO_ROOTS.get_or_init(|| vike_strategy::file::scan::StrategyRoots::mine_only(nowhere().into()))
}

/// Run `run` under `runs_root` in the test's own `held` runs (a daemon's: no other test holds, drops or reads them),
/// the local user's.
fn at<'a>(held: &'a HeldRuns, runs_root: &'a Path, run: &'a str) -> HeldAs<'a> {
    HeldAs { held, runs_root, run, user: LOCAL_USER_ID }
}

/// The test's job `run`, the local user's, held in `held` under [`nowhere`]: a run no runs root saves.
fn job<'a>(held: &'a HeldRuns, run: &'a str) -> Option<HeldAs<'a>> {
    Some(at(held, nowhere(), run))
}

/// A profile over 1-minute bars that keeps its trade list ([`KEEPS_THE_LIST`]): the request these summaries wrap
/// (each run's whole answer is the test's own).
const MINUTE: &str = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
                      interval = \"1m\"\nfrom = \"0\"\nto = \"100000\"\n\n[account]\ninitial_capital = 1000.0\n\n\
                      [report]\nclosed_trades_list = true\n\n\
                      [strategy]\nfile = \"trend/buy_hold.rs\"\n[strategy.params]\n\
                      size = { order_units = 1.0 }\n";

/// The table that keeps [`MINUTE`]'s trade list (decision 0078's amendment of 2026-12-28).
const KEEPS_THE_LIST: &str = "[report]\nclosed_trades_list = true\n\n";

/// A `RunBacktest` of [`MINUTE`].
fn backtest() -> Request {
    Request::RunBacktest(MINUTE.to_string())
}

/// A `RunBacktest` of [`MINUTE`] without [`KEEPS_THE_LIST`]: a profile as written by default, which keeps no list.
fn backtest_keeping_no_list() -> Request {
    assert!(MINUTE.contains(KEEPS_THE_LIST));
    Request::RunBacktest(MINUTE.replace(KEEPS_THE_LIST, ""))
}

/// A 1-minute summary's terms that keep the list, at 252 periods a year.
const KEPT_252: SummaryTerms = SummaryTerms { periods_per_year: 252.0, trades_kept: true };

fn trade(i: usize) -> Trade {
    Trade {
        entry_price: 100.0 + i as f64,
        exit_price: 101.0 + i as f64,
        size: 1.0,
        pnl: 1.0,
        commissions: 0.1,
        entry_timestamp: i as i64,
        exit_timestamp: i as i64 + 1,
        symbol: "BTCUSDT".to_string(),
        mae: 0.0,
        mfe: 0.0,
        is_long: true,
    }
}

/// `steps` of a curve whose every value carries all its digits.
fn curve(steps: usize) -> (Vec<f64>, Vec<i64>) {
    let equity = (0..steps).map(|i| 10_000.0 + (i % 97) as f64 + (i as f64).sqrt() / 3.0).collect();
    (equity, (0..steps as i64).map(|i| 1_704_067_200_000 + i * 60_000).collect())
}

fn whole(trades: usize) -> TradingRecordWire {
    let (equity_curve, equity_timestamp) = curve(5_000);
    TradingRecordWire {
        final_equity: *equity_curve.last().unwrap(),
        equity_timestamp,
        equity_curve,
        n_trades: trades,
        trades: (0..trades).map(trade).collect(),
        ..TradingRecordWire::default()
    }
}

/// Page `page` of the trades of the run `at` names (point `point`).
fn page(at: HeldAs<'_>, point: Option<usize>, page: usize) -> TradesPageWire {
    match trades_page(at, point, page, 200) {
        Response::TradesPage(page) => page,
        other => panic!("a held run pages: {other:?}"),
    }
}

/// Every page of the whole curve of the run `at` names through [`curve_page`], each encoded and decoded as its own
/// frame, joined: the curve a client reads back.
fn read_back(at: HeldAs<'_>) -> (Vec<f64>, Vec<i64>) {
    let (mut equity, mut timestamp) = (Vec::new(), Vec::new());
    for page in 0.. {
        let answer = curve_page(at, page, CURVE_PAGE_SIZE_MAX, None);
        let frame = serde_json::to_vec(&answer).expect("a page encodes");
        assert!(frame.len() < vike_hub_protocol::frame::MAX_FRAME_LEN as usize);
        match serde_json::from_slice(&frame).expect("a page decodes") {
            Response::CurvePage(part) if part.equity.is_empty() => break,
            Response::CurvePage(part) => {
                equity.extend(part.equity);
                timestamp.extend(part.timestamp);
            }
            other => panic!("a held curve pages: {other:?}"),
        }
    }
    (equity, timestamp)
}

fn bits(curve: &[f64]) -> Vec<u64> {
    curve.iter().map(|v| v.to_bits()).collect()
}

/// A single run whose profile keeps its trade list ([`KEEPS_THE_LIST`]) is answered summarized and its trades and
/// whole curve page; and past [`HELD_RUNS`] newer runs it,
/// which was saved, reads the same pages from its saved run, by the same id, and is refused in words once neither
/// holds it. The test's own held runs, so no other test's run drops it or is dropped by its fillers.
#[test]
fn a_summarized_run_is_held_paged_then_read_from_its_saved_run() {
    let held = HeldRuns::default();
    let runs = ScratchRuns::new();
    let id = opened(runs.path(), LOCAL_USER_ID);
    let run = at(&held, runs.path(), &id);
    let inner = backtest();
    let Response::RunSummary(summary) = summarized(inner, no_roots(), Some(run), |_| {
        (Response::RunResult(Box::new(whole(450))), WholeRecords::default())
    }) else {
        panic!("a single run answers its summary");
    };
    assert_eq!(summary.run, id, "named by its job's id");
    assert_eq!(summary.point, None);
    assert_eq!(summary.n_trades, 450);
    assert_eq!(summary.curve_len, 5_000);
    // Read from memory: the run is not finished yet, so its saved run answers nothing.
    let pages: Vec<TradesPageWire> = (0..3).map(|p| page(run, None, p)).collect();
    assert_eq!(pages.iter().map(|p| p.trades.len()).collect::<Vec<_>>(), vec![200, 200, 50]);
    let joined: Vec<Trade> = pages.into_iter().flat_map(|p| p.trades).collect();
    assert_eq!(joined, (0..450).map(trade).collect::<Vec<_>>());
    let (equity, timestamp) = read_back(run);
    assert_eq!(bits(&equity), bits(&whole(0).equity_curve), "the whole curve, held, to the bit");
    assert_eq!(timestamp, whole(0).equity_timestamp);

    // The single run is saved into the directory its job opened, as a serving daemon saves it.
    let trades = || -> Vec<u8> {
        let pages: Vec<_> = (0..3).map(|p| page(run, None, p)).collect();
        serde_json::to_vec(&pages).expect("encodes")
    };
    let held_pages = trades();
    finish(run, held_curve(run).as_deref());

    for filler in 0..HELD_RUNS {
        let inner = backtest();
        let filler = format!("t-filler-{filler}");
        summarized(inner, no_roots(), job(&held, &filler), |_| {
            (Response::RunResult(Box::new(whole(1))), WholeRecords::default())
        });
    }
    assert!(held_curve(run).is_none(), "the held copy was dropped");
    // Read by the same id from the run it saved: the very pages, the curve to the bit.
    assert_eq!(trades(), held_pages, "the saved run pages what memory paged");
    let (equity, timestamp) = read_back(run);
    assert_eq!(bits(&equity), bits(&whole(0).equity_curve), "read from the saved run");
    assert_eq!(timestamp, whole(0).equity_timestamp);
    // The run is gone where its saved run is not (the reads above held it again: dropped first).
    forget(run);
    let unsaved = at(&held, nowhere(), &id);
    for gone in [trades_page(unsaved, None, 0, 200), curve_page(unsaved, 0, 10, None)] {
        match gone {
            Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: why, .. }) => {
                assert!(why.contains("no summarized run") && why.contains("Run it again"), "{why}")
            }
            other => panic!("a run neither held nor saved is refused in words: {other:?}"),
        }
    }
}

/// **Two runs of one id in two runs roots are two runs** (a run id is unique only under its root,
/// `vike_runs::create_run_dir`: two users' jobs opened in one second take the same id in their two homes): each is held,
/// saved and read as its own, and holding one never drops the other.
#[test]
fn one_id_in_two_runs_roots_is_two_held_runs() {
    let held = HeldRuns::default();
    let (first, second) = (ScratchRuns::new(), ScratchRuns::new());
    let id = opened(first.path(), LOCAL_USER_ID);
    assert_eq!(opened(second.path(), LOCAL_USER_ID), id, "the premise: one id in both roots");
    let runs = [at(&held, first.path(), &id), at(&held, second.path(), &id)];
    for (run, trades) in runs.into_iter().zip([3, 5]) {
        summarized(backtest(), no_roots(), Some(run), |_| {
            (Response::RunResult(Box::new(whole(trades))), WholeRecords::default())
        });
    }
    for (run, trades) in runs.into_iter().zip([3, 5]) {
        assert_eq!(page(run, None, 0).trades.len(), trades, "held: each root's own");
        let points = saved_points_of(run).expect("each holds its point");
        let kept = points.trades.map(|kept| kept.trades.len());
        assert_eq!(kept, Some(trades), "what each run's saver keeps is its own");
        finish(run, held_curve(run).as_deref());
        forget(run);
    }
    for (run, trades) in runs.into_iter().zip([3, 5]) {
        assert_eq!(page(run, None, 0).trades.len(), trades, "saved: each root's own");
    }
}

/// **Another user's run is no run of this one's** (decision 0078's amendment of 2026-12-10 on reads): held or saved, a
/// read of it by another user is answered exactly as a read of an id that names nothing, for each of the three reads.
#[test]
fn another_users_run_is_refused_as_an_unknown_id() {
    let held = HeldRuns::default();
    let runs = ScratchRuns::new();
    let id = opened(runs.path(), LOCAL_USER_ID);
    let run = at(&held, runs.path(), &id);
    let inner = backtest();
    summarized(inner, no_roots(), Some(run), |_| {
        (Response::RunResult(Box::new(whole(5))), WholeRecords::default())
    });
    finish(run, held_curve(run).as_deref());
    let reads = |user: &str, root: &Path| -> Vec<String> {
        let read = HeldAs { user, ..at(&held, root, &id) };
        [
            trades_page(read, None, 0, 200),
            paramscan_rows_page(read, 0, 10),
            curve_page(read, 0, 10, None),
        ]
        .iter()
        .map(|answer| serde_json::to_string(answer).expect("encodes"))
        .collect()
    };
    let nothing = ScratchRuns::new();
    let unknown = reads("someone-else", nothing.path());
    assert!(unknown.iter().all(|answer| answer.contains("no summarized run")), "{unknown:?}");
    assert_eq!(reads("someone-else", runs.path()), unknown, "held and saved: another user's");
    forget(run);
    assert_eq!(reads("someone-else", runs.path()), unknown, "saved only: another user's");
    let mine = reads(LOCAL_USER_ID, runs.path());
    assert!(mine.iter().all(|answer| !answer.contains("no summarized run")), "{mine:?}");
}

/// **A job's reads go by its saved run, memory a cache in front of it** (decision 0078's amendment of 2026-12-10 on
/// reads), through the daemon's own jobs and saver: a summarized profile run answers its job's id as both `run` and
/// `saved_run`, and its trades and its whole curve, and a summarized profile search's rows, read the same
/// bytes from memory and, their held copies dropped as a restart drops them, from the runs they saved.
#[test]
fn a_jobs_reads_answer_the_same_bytes_from_memory_and_from_its_saved_run() {
    let runs = ScratchRuns::new();
    let store = seeded();
    let study = StudyDirs {
        runs_root: runs.path().to_path_buf(),
        strategies: crate::studio_run::StrategyFiles::stand_in(vike_strategy_lab::stand_in),
        save_backtest_runs: true,
        ..StudyDirs::working_directory()
    };
    let study = Arc::new(study);
    let jobs = Jobs::new(Arc::clone(&store), Arc::clone(&study));
    let rebuild = CurveRebuild { store: &store, build: None };
    let answered = |request: Request| {
        let summarized = Request::Summarized(Box::new(request));
        let (job, _) = jobs
            .submit(summarized, LOCAL_USER_ID, &study, None, &vike_model::DataRule::default())
            .expect("a job");
        let answer = job.answer_within(Duration::from_secs(120)).expect("the run ends");
        job.wait_settled();
        (job.id().to_string(), Response::clone(&answer))
    };
    let single_profile =
        search_profile().replace("\n[paramscan]\ntime_limit_ms = [60000, 120000, 180000]\n", "");
    let (single, answer) = answered(Request::RunBacktest(single_profile));
    let Response::RunSummary(summary) = answer else { panic!("a summary: {answer:?}") };
    assert_eq!(
        (summary.run.as_str(), summary.saved_run.as_str()),
        (single.as_str(), single.as_str())
    );
    assert!(summary.n_trades > 0, "the run traded");
    let (search, answer) = answered(Request::RunParamscanProfile {
        profile_toml: search_profile(),
        rank_by: None,
        search: None,
    });
    let Response::ParamscanProfileSummary(found) = answer else { panic!("a search: {answer:?}") };
    assert_eq!((found.run.as_str(), found.saved_run.as_str()), (search.as_str(), search.as_str()));
    assert_eq!(found.total, 3, "one row a point");
    let reads = [
        Request::ReadTrades { run: single.clone(), point: None, page: 0, page_size: 200 },
        Request::ReadCurve { run: single.clone(), page: 0, page_size: 100_000 },
        Request::ReadParamscanRows { run: search.clone(), page: 0, page_size: 2 },
        Request::ReadParamscanRows { run: search.clone(), page: 1, page_size: 2 },
    ];
    let answers = || -> Vec<String> {
        reads
            .iter()
            .map(|asked| {
                let answer =
                    read(asked, &study.held, LOCAL_USER_ID, runs.path(), &rebuild).expect("a read");
                serde_json::to_string(&answer).expect("encodes")
            })
            .collect()
    };
    let from_memory = answers();
    assert!(from_memory.iter().all(|answer| !answer.contains("\"Error\"")), "{from_memory:?}");
    for run in [&single, &search] {
        let dir = vike_runs::finished_run_dir(runs.path(), run).expect("saved under the job's id");
        // A single run keeps its points and trades, a search the report its rows are made from: no copy of them.
        let sections = vike_runs::run_sections(&dir).expect("its sections").expect("a run");
        let pages = [vike_runs::POINTS_SECTION, vike_runs::REPORT_SECTION];
        assert!(sections.iter().any(|s| pages.contains(&s.as_str())), "{run}: {sections:?}");
        forget(at(&study.held, runs.path(), run));
    }
    assert_eq!(answers(), from_memory, "the saved runs answer the bytes memory did");
}

/// A failure is the run's own; a request none of the two has no summary.
#[test]
fn a_failure_passes_through_and_a_request_with_no_summary_is_refused() {
    let held = HeldRuns::default();
    let inner = backtest();
    let failed = summarized(inner, no_roots(), job(&held, "t-failed"), |_| {
        (Response::Error("compile: nope".to_string()), WholeRecords::default())
    });
    assert!(matches!(failed, Response::Error(why) if why == "compile: nope"));
    let refused = summarized(Request::Ping, no_roots(), None, |_| unreachable!("nothing runs"));
    assert!(
        matches!(refused, Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: why, .. }) if why.contains("Ping has no summary"))
    );
    // A `RunBacktest` is summarized at its profile's annualization: a 1-minute profile's, and a profile
    // that does not parse runs to its own refusal, which passes through.
    let minute = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
                  interval = \"1m\"\nfrom = \"0\"\nto = \"100000\"\n\n[account]\ninitial_capital = 1000.0\n\n\
                  [strategy]\nfile = \"trend/buy_hold.rs\"\n[strategy.params]\n\
                  size = { order_units = 1.0 }\n";
    let terms = summary_terms(&Request::RunBacktest(minute.to_string()), no_roots());
    let terms_of_a_minute_profile =
        SummaryTerms { periods_per_year: periods_per_year_for(Some("1m")), trades_kept: false };
    assert_eq!(terms, Ok(terms_of_a_minute_profile), "a profile without the key keeps no list");
    let kept = summary_terms(&backtest(), no_roots()).map(|terms| terms.trades_kept);
    assert_eq!(kept, Ok(true), "[report] closed_trades_list = true keeps it");
    let broken = summarized(Request::RunBacktest("[[".to_string()), no_roots(), None, |_| {
        (
            Response::Error("profile parse/validate failed: nope".to_string()),
            WholeRecords::default(),
        )
    });
    assert!(matches!(broken, Response::Error(why) if why.contains("parse/validate failed")));
    // A summary no job asked for names no run and is held nowhere.
    let inner = backtest();
    let Response::RunSummary(unheld) = summarized(inner, no_roots(), None, |_| {
        (Response::RunResult(Box::new(whole(3))), WholeRecords::default())
    }) else {
        panic!("a single run answers its summary");
    };
    assert!(unheld.run.is_empty());
}

/// What a sandboxed child streams (its answer, its trades and curve) is held as the same summary made in this
/// process would be: the run named in the answer.
#[test]
fn a_childs_streamed_summary_is_held_as_an_in_process_one() {
    let Summary::Run(single, trades, curve, None) = summarize_answer(
        Response::RunResult(Box::new(whole(7))),
        WholeRecords::default(),
        KEPT_252,
    ) else {
        panic!("a run summarizes as a run, its curve whole");
    };
    let answer = Response::RunSummary(Box::new(single.to_wire()));
    let streamed = summary_from_child(Some(single), answer, trades, curve, None);
    let held = HeldRuns::default();
    let Response::RunSummary(single) = hold_summary(streamed, job(&held, "t-child-single")) else {
        panic!("a run answers its summary")
    };
    let run = at(&held, nowhere(), &single.run);
    assert_eq!(page(run, None, 0).trades, (0..7).map(trade).collect::<Vec<_>>());
    assert_eq!(bits(&read_back(run).0), bits(&whole(7).equity_curve));
}

/// **A run past the old frame cap reads back whole** (decision 0078's amendment of 2026-11-18): five years of
/// 1-minute steps, whose whole answer `vike_hub_protocol::frame::MAX_FRAME_LEN` refuses, are held (as
/// [`summarize_answer`] leaves a single run's curve: its summary over a curve that size is the client crate's
/// `summary_tests.rs`'s) and read back through `Request::ReadCurve`'s pages, each under the cap, bit for bit; and once
/// the run is saved and its held copy gone, the saved run answers the same pages by the same id.
#[test]
fn a_run_past_the_frame_cap_is_held_and_read_back_whole_then_read_from_its_saved_run() {
    let steps = 1826 * 1440;
    let (equity, timestamp) = curve(steps);
    let long = TradingRecordWire {
        equity_curve: equity.clone(),
        equity_timestamp: timestamp.clone(),
        ..TradingRecordWire::default()
    };
    let mut whole_len = Count(0);
    serde_json::to_writer(&mut whole_len, &Response::RunResult(Box::new(long))).expect("encodes");
    assert!(whole_len.0 > vike_hub_protocol::frame::MAX_FRAME_LEN as usize, "{}", whole_len.0);
    let held = HeldRuns::default();
    let runs = ScratchRuns::new();
    let id = opened(runs.path(), LOCAL_USER_ID);
    let run = at(&held, runs.path(), &id);
    let curve = RunEquityCurve { equity: equity.clone(), timestamp: timestamp.clone() };
    let single = RunSummaryDocument { curve_len: steps, ..RunSummaryDocument::default() };
    let Response::RunSummary(summary) =
        hold_summary(Summary::Run(Box::new(single), Some(Vec::new()), curve, None), Some(run))
    else {
        panic!("a single run answers its summary");
    };
    // Read from memory: the run is not finished yet, so its saved run answers nothing.
    let (back_equity, back_timestamp) = read_back(at(&held, runs.path(), &summary.run));
    assert_eq!(bits(&back_equity), bits(&equity));
    assert_eq!(back_timestamp, timestamp);

    // Saved: the run directory keeps the held curve, and a read by its id, the held copy gone, is the same curve.
    finish(run, held_curve(run).as_deref());
    forget(run);
    let (saved_equity, saved_timestamp) = read_back(run);
    assert_eq!(bits(&saved_equity), bits(&equity));
    assert_eq!(saved_timestamp, timestamp);
    assert!(matches!(curve_page(at(&held, runs.path(), "../etc"), 0, 1, None),
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: why, .. }) if why.contains("no summarized run")));
}

/// A writer that only counts, so a frame's length is measured without holding the frame.
struct Count(usize);

impl std::io::Write for Count {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A run of the runs database `runs_root` opened as a job of `user` opens one (`vike_runs::open_run`, its record naming
/// that user first): the id a summarized run is held under and then saved into. Answers its id.
fn opened(runs_root: &Path, user: &str) -> String {
    let record = serde_json::to_vec(&serde_json::json!({ "user": user })).unwrap();
    vike_runs::open_run(runs_root, 1_800_000_000, &record, None).unwrap().run_id
}

/// Finish the run `run` names as the saver finishes a summarized single run
/// (`crate::backtesthub_server::saved_run`'s `save_studio`): its whole `curve`, what its held copy's reads page
/// ([`saved_points_of`]), the manifest last.
fn finish(run: HeldAs<'_>, curve: Option<&RunEquityCurve>) {
    let (runs_root, id) = (run.runs_root, run.run);
    let manifest = saved_manifest(id, "single");
    let points = saved_points_of(run);
    let extras = vike_runs::RunExtras {
        equity_curve: curve,
        points: points.as_ref().map(|points| points.points.as_slice()),
        trades: points.as_ref().and_then(|points| points.trades.as_ref()),
        ..Default::default()
    };
    let dir = runs_root.join(id);
    vike_runs::write_run_with(&dir, &manifest, &serde_json::json!({}), &extras).unwrap();
}

/// The manifest the saver finishes the summarized run `id` of `protocol` (`single`, `paramscan`) with.
fn saved_manifest(id: &str, protocol: &str) -> vike_runs::RunManifest {
    vike_runs::RunManifest {
        schema: vike_runs::MANIFEST_SCHEMA,
        run_id: id.to_string(),
        kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
        produced_by: "test".to_string(),
        started_at: vike_model::time::utc_rfc3339(1_800_000_000),
        finished_at: vike_model::time::utc_rfc3339(1_800_000_001),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: vike_runs::RunConfig { path: None, name: None },
        detail: serde_json::json!({ "protocol": protocol }),
        kept_rows: Vec::new(),
        cost: None,
    }
}

/// `value` with each key today's build writes, under its JSON pointer, put back to the word a build before the
/// commission rename (`33d9a4c562`) wrote: `(pointer, today's key, the old key)`, each one present.
fn in_old_words(mut value: serde_json::Value, renames: &[(&str, &str, &str)]) -> serde_json::Value {
    for (pointer, now, then) in renames {
        let object =
            value.pointer_mut(pointer).and_then(serde_json::Value::as_object_mut).expect(pointer);
        let kept = object.remove(*now).expect(now);
        object.insert(then.to_string(), kept);
    }
    value
}

/// Finish the run `id` under `runs_root` as an older build saved it: `sections` as that build wrote them, then the
/// manifest of a summarized run of `protocol`.
fn save_old(runs_root: &Path, id: &str, protocol: &str, sections: &[(&str, Vec<u8>)]) {
    let mut results = vike_runs::RunWriter::create_in(&runs_root.join(id)).unwrap();
    for (name, bytes) in sections {
        results.section(name, bytes).unwrap();
    }
    results.finish_run(&saved_manifest(id, protocol)).unwrap();
}

/// **A run saved before the commission rename reads by its id** (decision 0324: the disk keeps what every older build
/// wrote; a server refused such runs' reads on 2026-12-23, `missing field commissions_paid`): a single run's point with
/// its cost stamp's `fees_paid` and its trades' `fees`, and a search's report with its row's `total_fees` and
/// `charged.fees`, the keys a build before `33d9a4c562` saved, page their trades, their whole curve and their rows,
/// the commission totals whole.
#[test]
fn a_run_saved_before_the_commission_rename_reads_by_its_id() {
    use vike_analytics::metric_catalog::MetricId;
    use vike_analytics::paramscan::{RankBy, RankMetric};
    use vike_analytics::realism::{RealismStamp, RealismStampCosts};
    use vike_backtesthub_client::document::CostModelStampDocument;
    let held = HeldRuns::default();
    let runs = ScratchRuns::new();

    let single = opened(runs.path(), LOCAL_USER_ID);
    let stamp = CostModelStampDocument { commissions_paid: -1.5, ..Default::default() };
    let point = RunSummaryDocument { n_trades: 1, cost_model: Some(stamp), ..Default::default() };
    let point = serde_json::to_value([point]).unwrap();
    let point = in_old_words(point, &[("/0/cost_model", "commissions_paid", "fees_paid")]);
    let trades =
        RunTrades { schema: vike_runs::TRADES_SCHEMA, trades: vec![trade(0)], source_len: 1 };
    let trades = in_old_words(
        serde_json::to_value(trades).unwrap(),
        &[("/trades/0", "commissions", "fees")],
    );
    let (equity, timestamp) = curve(3);
    let whole = RunEquityCurve { equity: equity.clone(), timestamp: timestamp.clone() };
    let sections = [
        (vike_runs::POINTS_SECTION, rmp_serde::to_vec_named(&point).unwrap()),
        (vike_runs::TRADES_SECTION, trades.to_string().into_bytes()),
        (vike_runs::EQUITY_CURVE_SECTION, whole.to_bytes()),
    ];
    save_old(runs.path(), &single, "single", &sections);
    let dir = vike_runs::finished_run_dir(runs.path(), &single).unwrap();
    let points = points_of_saved(&dir).expect("its points read");
    let paid = points.first().and_then(|(point, _)| point.cost_model.as_ref());
    assert_eq!(paid.map(|stamp| stamp.commissions_paid), Some(-1.5));
    let run = at(&held, runs.path(), &single);
    assert_eq!(page(run, None, 0).trades, vec![trade(0)], "each trade's commissions read");
    let (back_equity, back_timestamp) = read_back(run);
    assert_eq!(bits(&back_equity), bits(&equity), "its whole curve");
    assert_eq!(back_timestamp, timestamp);

    let search = opened(runs.path(), LOCAL_USER_ID);
    let record = vike_analytics::TradingRecord {
        equity_curve: vec![1000.0, 1010.0],
        final_equity: 1010.0,
        ..Default::default()
    };
    let mut results = TradingResults::from_record(None, &record, 252.0);
    results.extended.as_mut().expect("a recorded run's extended block").total_commissions = 0.75;
    let charged = RealismStampCosts {
        commissions: "venue fees: binance".to_string(),
        slippage: "none".to_string(),
        funding: "not applicable".to_string(),
    };
    results.realism = Some(RealismStamp::new(std::iter::empty(), charged, None));
    let report = ParamscanReport {
        rows: vec![ParamscanRow {
            overrides: Vec::new(),
            report: Some(results),
            error: None,
            score: None,
        }],
        rank_by: RankBy::Metric(RankMetric::Sharpe),
        summary: None,
        account_currency: None,
        engine: Default::default(),
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        overfit: None,
    };
    let report = in_old_words(
        serde_json::to_value(report).unwrap(),
        &[
            ("/rows/0/report/extended", "total_commissions", "total_fees"),
            ("/rows/0/report/realism/charged", "commissions", "fees"),
        ],
    );
    save_old(
        runs.path(),
        &search,
        "paramscan",
        &[(vike_runs::REPORT_SECTION, report.to_string().into_bytes())],
    );
    let dir = vike_runs::finished_run_dir(runs.path(), &search).unwrap();
    let rows = rows_of_saved(&dir).expect("its report reads");
    let total = rows.first().and_then(|row| row.report.as_ref());
    assert_eq!(total.and_then(|table| table.metric(MetricId::TotalCommissions)), Some(0.75));
    let read = paramscan_rows_page(at(&held, runs.path(), &search), 0, 10);
    assert!(matches!(read, Response::ParamscanRows(_)), "its rows page: {read:?}");
}

/// A store of 400 one-minute BTCUSDT bars of the seeded walk.
fn seeded() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars = vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some("BTCUSDT"));
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    store
        .append_bars(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", minute, &bars, None)
        .expect("seed");
    Arc::new(store)
}

/// Momentum over [`seeded`]'s bars, its positions closed by their time barrier, three points of it searched.
fn search_profile() -> String {
    "name = \"summarized_search\"\n\n[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
     interval = \"1m\"\nfrom = \"0\"\nto = \"2000000000\"\n\n[account]\ninitial_capital = 1000.0\n\n[strategy]\n\
     file = \"trend/momentum.rs\"\n[strategy.params]\nqty = 1.0\ntime_limit_ms = 180000\nvenue = \"binance\"\n\n\
     [paramscan]\ntime_limit_ms = [60000, 120000, 180000]\n"
        .to_string()
}

/// **A summarized search's data warnings cross as their notes' ids** (protocol 10), a line with no id carried: every
/// point read one slice, so the first point that says any speaks for the search, and a failed point says nothing.
#[test]
fn a_searchs_data_warnings_cross_as_their_ids() {
    use vike_analytics::paramscan::{ParamscanRow, RankBy, RankMetric};
    use vike_analytics::record::DataWarning;
    use vike_backtest::run::data_notes::NoteBacktestData;
    use vike_backtesthub_client::refusals::RefusalBacktesthubLegacy;
    let noted = DataWarning::of(&NoteBacktestData::UsdtRateNotFound);
    let older = "an older line";
    let record = vike_analytics::TradingRecord {
        equity_curve: vec![1000.0, 1010.0],
        final_equity: 1010.0,
        data_warnings: vec![noted.clone(), DataWarning::words_only(older.to_string())],
        ..Default::default()
    };
    let report = vike_analytics::results::TradingResults::from_record(None, &record, 252.0);
    let row = |report, error: Option<&str>| ParamscanRow {
        overrides: Vec::new(),
        report,
        error: error.map(str::to_string),
        score: None,
    };
    let search = ParamscanReport {
        rows: vec![row(None, Some("boom")), row(Some(report), None)],
        rank_by: RankBy::Metric(RankMetric::Sharpe),
        summary: None,
        account_currency: None,
        engine: Default::default(),
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        overfit: None,
    };
    let (summary, _) = summarize_paramscan(search, |_, _| Ok(())).expect("it summarizes");
    let id = noted.note.expect("the note renders back, so it keeps its id");
    assert_eq!(summary.data_warnings, [id, RefusalBacktesthubLegacy::carry(older)]);
    let words: Vec<String> = summary.to_document(&table_words).data_warnings;
    assert_eq!(words, [noted.words.as_str(), older], "an edge says the report's words");
}

/// `answer` is `Request::ReadTrades`'s refusal of the run `run`, which kept no trade list: its id, and words that name
/// the run and the key that keeps a list.
fn refused_naming_the_key(answer: Response, run: &str) {
    match answer {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { id, text, .. }) => {
            assert_eq!(id, "backtest.read.no_trade_list", "{text}");
            assert!(
                text.contains(run) && text.contains("[report] closed_trades_list = true"),
                "{text}"
            );
        }
        other => panic!("a run that kept no list is refused in words: {other:?}"),
    }
}

/// **A run whose profile keeps no trade list counts every trade and keeps none** (decision 0078's amendment of
/// 2026-12-28: «save trade only if user directly mention it in parameters»): a default profile's summarized run
/// answers its statistics over all its trades, saves no `vike_runs::TRADES_SECTION` (its curve as before), and its
/// trades' read is refused, from memory and from its saved run, in words naming the key.
#[test]
fn a_run_keeping_no_list_counts_its_trades_saves_none_and_refuses_their_read_naming_the_key() {
    let held = HeldRuns::default();
    let runs = ScratchRuns::new();
    let id = opened(runs.path(), LOCAL_USER_ID);
    let run = at(&held, runs.path(), &id);
    let Response::RunSummary(summary) =
        summarized(backtest_keeping_no_list(), no_roots(), Some(run), |_| {
            (Response::RunResult(Box::new(whole(450))), WholeRecords::default())
        })
    else {
        panic!("a single run answers its summary");
    };
    assert_eq!(summary.n_trades, 450, "its statistics count every trade");
    refused_naming_the_key(trades_page(run, None, 0, 200), &id);
    finish(run, held_curve(run).as_deref());
    forget(run);
    let dir = vike_runs::finished_run_dir(runs.path(), &id).unwrap();
    let sections = vike_runs::run_sections(&dir).unwrap().expect("a saved run's sections");
    assert!(sections.iter().any(|name| name == vike_runs::POINTS_SECTION), "{sections:?}");
    assert!(!sections.iter().any(|name| name == vike_runs::TRADES_SECTION), "{sections:?}");
    refused_naming_the_key(trades_page(run, None, 0, 200), &id);
    let (equity, _) = read_back(run);
    assert_eq!(bits(&equity), bits(&whole(0).equity_curve), "its whole curve is kept as before");
}

/// **A run saved before 2026-12-28 reads as it did** (decision 0078's amendment of that day changed what a NEW run
/// keeps, never what an older one reads): a single run an older build saved from a profile without the key kept its
/// trade section, and pages every trade by its id.
#[test]
fn a_run_saved_before_trades_were_kept_on_ask_pages_its_trades_as_it_did() {
    let held = HeldRuns::default();
    let runs = ScratchRuns::new();
    let id = opened(runs.path(), LOCAL_USER_ID);
    let point = RunSummaryDocument { n_trades: 3, ..Default::default() };
    let listed: Vec<Trade> = (0..3).map(trade).collect();
    let trades =
        RunTrades { schema: vike_runs::TRADES_SCHEMA, trades: listed.clone(), source_len: 3 };
    let sections = [
        (vike_runs::POINTS_SECTION, rmp_serde::to_vec_named(&[point]).unwrap()),
        (vike_runs::TRADES_SECTION, serde_json::to_vec(&trades).unwrap()),
    ];
    save_old(runs.path(), &id, "single", &sections);
    assert_eq!(page(at(&held, runs.path(), &id), None, 0).trades, listed, "every trade, as before");
}
