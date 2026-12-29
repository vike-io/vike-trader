//! **What a loaded file's `vector` export answered is what a run under `run.engine = "vector"` says**, for every
//! answer that is not signals: in this process, the child's own dispatch (`loaded_strategy_files`, then the run) over
//! doubles of the builds a sandboxed child hands for one `.rs` file. The signals themselves, a real file's through a
//! real child, are `crates/vike-backend/tests/strategy_file_vector.rs`'s.

use std::collections::BTreeMap;
use std::sync::Arc;

use vike_backtesthub_client::proto::{Request, Response};
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::Strategy;
use vike_simulator::OrderBrokerSimulator;
use vike_utility::errors::CarriedRefusal;

use super::loaded_strategy_files;
use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::dispatch::handle_request_here;
use crate::studio_run::{StrategyFileBuild, StrategyFileBuildVector, StrategyFileBuilds};

const TEXT: &str = "//! A.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"paper\"\n//!\n//! [params.size]\n\
                    //! type = \"size\"\n//! default = { percent_of_equity = 10 }\n//! ```\npub fn x() {}\n";

const PROFILE: &str = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1m\"\nkind = \"bar\"\n\
                       from = \"0\"\nto = \"100000000\"\n[account]\ninitial_capital = 1000.0\n\
                       margin_mode = \"Cross\"\n[run]\nengine = \"vector\"\n[strategy]\nfile = \"other/a.rs\"\n";

struct Idle;
impl Strategy<OrderBrokerSimulator> for Idle {
    fn on_bar(&mut self, _broker: &mut OrderBrokerSimulator, _bar: &Bar) {}
}

fn store() -> Arc<dyn HistoryStore + Send + Sync> {
    let memory = HistoryStoreMemory::new();
    let bars: Vec<Bar> = (0..60i64)
        .map(|i| Bar {
            timestamp: i * 60_000,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.0 + (i % 3) as f64,
            volume: 1.0,
            symbol: Some("BTCUSDT".into()),
        })
        .collect();
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    let binance = vike_model::SeriesOrigin::venue(vike_model::Venue::Binance);
    memory.append_bars(binance, "BTCUSDT", minute, &bars, None).expect("seed bars");
    Arc::new(memory)
}

/// The answer to a run of `profile`, its one `.rs` mount loaded as `build`.
fn answered(profile: &str, build: Result<StrategyFileBuilds, CarriedRefusal>) -> Response {
    let request = Request::RunBacktest(profile.to_string());
    let strategies = loaded_strategy_files(
        &request,
        vec![(build, None)],
        vec![(TEXT.to_string(), BTreeMap::new())],
    );
    let study = StudyDirs { strategies, ..StudyDirs::working_directory() };
    handle_request_here(request, &store(), &study, None)
}

/// The words the vector run of [`PROFILE`] is refused in.
fn refused(build: Result<StrategyFileBuilds, CarriedRefusal>) -> String {
    match answered(PROFILE, build) {
        Response::Refused(refusal) => refusal.text,
        other => panic!("a refusal, got {other:?}"),
    }
}

/// The saved document of the run of `profile` over `build`.
fn document(profile: &str, build: StrategyFileBuilds) -> serde_json::Value {
    match answered(profile, Ok(build)) {
        Response::Report(report) => {
            serde_json::from_str(&report.whole_text().expect("its document")).expect("JSON")
        }
        other => panic!("a report, got {other:?}"),
    }
}

/// **The signals a file's export answers are the run, and the run says which engine made it**: one long from bar 5
/// to bar 20 is one closed trade stamped `run.engine = vector`; the same profile with no `[run] engine` runs the
/// events (here a strategy that does nothing) and is stamped `events`.
#[test]
fn a_files_vector_signals_are_the_run_and_its_document_is_stamped_vector() {
    // The byte law (`vike_tactics::signal::Signal::byte`, pinned at the strategy boundary): 0 hold, 1 long, 3 close.
    let mut bytes = vec![0u8; 60];
    (bytes[5], bytes[20]) = (1, 3);
    let vector = document(PROFILE, answering(Ok(Some(bytes.clone()))));
    assert_eq!(vector["realism"]["values"]["run.engine"], "vector", "{vector}");
    assert_eq!(vector["n_trades"], 1, "{vector}");

    let events =
        document(&PROFILE.replace("[run]\nengine = \"vector\"\n", ""), answering(Ok(Some(bytes))));
    assert_eq!(events["realism"]["values"]["run.engine"], "events", "{events}");
    assert_eq!(events["n_trades"], 0, "the events ran the strategy, which does nothing: {events}");
}

fn idle() -> StrategyFileBuild {
    Box::new(|_params, _facts| Ok(Box::new(Idle)))
}

/// The builds of a file whose vector export answers `answered`.
fn answering(answered: Result<Option<Vec<u8>>, Option<usize>>) -> StrategyFileBuilds {
    let vector: StrategyFileBuildVector = Box::new(move |_bars, _params| answered.clone());
    (idle(), None, Some(vector))
}

/// A file that states no `vector`, an export that answers another number of signals than the run has bars, one
/// that failed and one whose answer holds a byte that is no signal are each refused in their own words, the file
/// named; a double with no vector build at all is a file with no export.
#[test]
fn every_answer_that_is_not_signals_refuses_the_vector_run_by_name() {
    let no_vector = "cannot run \"other/a.rs\": it has no vector export";
    for build in [answering(Ok(None)), (idle(), None, None)] {
        let words = refused(Ok(build));
        assert!(words.contains(no_vector), "{words}");
    }
    let words = refused(Ok(answering(Err(Some(3)))));
    assert!(
        words.contains("the vector export of \"other/a.rs\" answered 3 signals for 60 bars"),
        "{words}"
    );
    let words = refused(Ok(answering(Err(None))));
    assert!(
        words.contains("the vector export of \"other/a.rs\" gave no signals: it panicked"),
        "{words}"
    );
    let words = refused(Ok(answering(Ok(Some(vec![u8::MAX; 60])))));
    assert!(words.contains("gave no signals: it answered a byte that is no signal"), "{words}");
}

/// A file that did not LOAD is refused as that under `run.engine = "vector"` too, in the load's words: never as a
/// file with no vector export, which would send its author to the events for a file that runs on neither.
#[test]
fn a_file_that_did_not_load_is_refused_as_that_not_as_a_file_with_no_vector() {
    let words = refused(Err(CarriedRefusal::from("no jail on this box")));
    assert!(words.contains("no jail on this box"), "{words}");
    assert!(!words.contains("no vector export"), "{words}");
}
