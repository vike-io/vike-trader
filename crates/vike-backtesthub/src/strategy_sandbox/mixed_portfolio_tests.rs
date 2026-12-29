//! **A portfolio mixing a `.rhai` and a `.rs` file runs in ONE child** (decision 0300's amendment of 2026-12-14): the
//! hub reads both for the child in mount order (`super::rust_files_of`), and the child (`super::serve_child` over two
//! OS pipes, on a thread of its own, this side's relay answering its reads) gives its one build to the `.rs` mount and
//! compiles the `.rhai` mount from the text the hub read. Each mount's row is that file's own one-mount portfolio's
//! through the same child, the account trades both mounts' trades, and its PnL is the hand count: every bar one up,
//! a round trip held two bars, so each closed trade makes 2 a unit. A child whose every build is refused runs no
//! script. On the core, the `.rs` mount's build is handed that mount's own file, and a run there never asks the
//! simulator's build.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use vike_analytics::results::{TradingResults, TradingResultsMount};
use vike_backtesthub_client::proto::{Request, Response};
use vike_core::LiveBroker;
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_hub_protocol::child_pipe::{send_build, write_message_named};
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{OrderBroker, OrderPlacement, SeriesOrigin, Strategy, Venue};
use vike_simulator::OrderBrokerSimulator;
use vike_utility::errors::CarriedRefusal;

use super::wire::ChildRequest;
use super::{relay, rust_files_of, serve_child};
use crate::backtesthub_server::saved_run::take_trade_ledger;
use crate::studio_run::{
    StrategyFileBuild, StrategyFileBuildCore, StrategyFileBuilds, StrategyFiles,
};

const HOUR: i64 = 3_600_000;
const BARS: i64 = 24;
const CASH: f64 = 100_000.0;
const BUILD: &str = "the build";
const RHAI_FILE: &str = "other/trips.rhai";
const RS_FILE: &str = "other/trips.rs";
/// What the Rhai mount buys and sells, and what the Rust mount does.
const RHAI_SIZE: f64 = 2.0;
const RS_SIZE: f64 = 3.0;

/// The Rhai mount: buy [`RHAI_SIZE`] every fourth bar and sell it two bars later.
const RHAI: &str = "// Round trips.\n//\n// ```toml\n// [strategy]\n// runs_on = \"backtest\"\n// ```\n\
                    fn on_bar(strategy) {\n    let i = index();\n    \
                    if i % 4 == 0 { strategy.order(Long).label(\"in\").size(2.0); }\n    \
                    if i % 4 == 2 { strategy.order(Short).label(\"out\").size(2.0); }\n}\n";

/// The Rust mount's text, as the hub read it: [`RoundTrips`] stands in for its build.
const RS: &str = "//! Round trips.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! ```\n\
                  pub fn x() {}\n";

/// The Rust mount, compiled in: what [`RHAI`] does, [`RS_SIZE`] a time, on its own symbol.
struct RoundTrips {
    symbol: &'static str,
    seen: usize,
}

impl<B: OrderBroker> Strategy<B> for RoundTrips {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        let i = self.seen;
        self.seen += 1;
        let side = match i % 4 {
            0 => 1,
            2 => -1,
            _ => return,
        };
        let symbol = broker.symbol(self.symbol).expect("the mount's symbol");
        broker.place(symbol, "", side, RS_SIZE, OrderPlacement::Market, false);
    }
}

/// The one build a child is named for the Rust mount on ETHUSDT.
fn rust_build() -> Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)> {
    let build: StrategyFileBuild = Box::new(|_params, _facts| {
        Ok(Box::new(RoundTrips { symbol: "ETHUSDT", seen: 0 })
            as Box<dyn Strategy<OrderBrokerSimulator>>)
    });
    vec![(Ok((build, None, None)), None)]
}

/// Binance BTCUSDT and ETHUSDT, [`BARS`] hourly bars each, priced `100 + i` and `200 + i` throughout.
fn store() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    for (symbol, base) in [("BTCUSDT", 100.0), ("ETHUSDT", 200.0)] {
        let bars: Vec<Bar> = (0..BARS)
            .map(|i| {
                let price = base + i as f64;
                Bar::ohlcv(i * HOUR, price, price, price, price, 1.0)
            })
            .collect();
        let hourly = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
        store
            .append_bars(SeriesOrigin::venue(Venue::Binance), symbol, hourly, &bars, None)
            .expect("seed bars");
    }
    Arc::new(store)
}

/// A portfolio of `mounts` (`(file, symbol)`, in mount order), over exactly their symbols.
fn portfolio(mounts: &[(&str, &str)]) -> Request {
    let symbols: Vec<String> = mounts.iter().map(|(_, symbol)| format!("{symbol:?}")).collect();
    let mut profile = format!(
        "[data]\nvenue = \"binance\"\nsymbols = [{}]\nkind = \"bar\"\ninterval = \"1h\"\n\
         from = \"0\"\nto = \"{}\"\n\n[account]\ninitial_capital = {CASH:?}\n",
        symbols.join(", "),
        BARS * HOUR - 1
    );
    for (file, symbol) in mounts {
        profile.push_str(&format!(
            "\n[[mounts]]\nsymbols = [{symbol:?}]\n[mounts.strategy]\nfile = \"{file}\"\n"
        ));
    }
    Request::RunBacktest(profile)
}

/// `request` answered by a child handed `texts` (one a mount) and `builds` (one a `.rs` mount), its reads answered
/// from `store` by this side's relay, as a client reads it (the trade ledger taken off).
fn answer_through_a_child(
    request: &Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    texts: &[&str],
    builds: Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)>,
) -> Response {
    let (mut from_child, child_out) = io::pipe().expect("pipe up");
    let (child_in, mut to_child) = io::pipe().expect("pipe down");
    let child = thread::spawn(move || {
        let _ = serve_child(Box::new(child_in), Box::new(child_out), None, BUILD, builds);
    });
    let no_models = BTreeMap::new();
    let relayed = relay::relay_witnessed(
        &mut to_child,
        &mut from_child,
        BUILD,
        request,
        texts.iter().map(|text| (*text, &no_models)).collect(),
        store.as_ref(),
        &|| {},
        None,
        None,
        None,
    );
    drop(to_child);
    child.join().expect("the child's half");
    let answered = relayed.unwrap_or_else(|stopped| panic!("the relay stopped: {}", stopped.why));
    take_trade_ledger(answered.response).0
}

/// [`answer_through_a_child`]'s report.
fn report_through_a_child(
    request: &Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    texts: &[&str],
    builds: Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)>,
) -> TradingResults {
    match answer_through_a_child(request, store, texts, builds) {
        Response::Report(report) => {
            serde_json::from_str(&report.whole_text().expect("its document")).expect("a report")
        }
        other => panic!("a portfolio answers its report: {other:?}"),
    }
}

/// `report`'s one mount table, row by row.
fn rows(report: &TradingResults) -> &[TradingResultsMount] {
    &report.mounts.as_ref().expect("a portfolio's report carries its mounts").rows
}

/// **The hub hands a mixed portfolio to the child**: both files read in mount order, the `.rhai` one too, where the
/// route refused the mix before.
#[test]
fn a_mixed_portfolio_is_read_for_its_child_in_mount_order() {
    let dir = tempfile::tempdir().expect("strategies folder");
    std::fs::create_dir_all(dir.path().join("other")).expect("folder");
    std::fs::write(dir.path().join(RHAI_FILE), RHAI).expect("the .rhai file");
    std::fs::write(dir.path().join(RS_FILE), RS).expect("the .rs file");
    let hub = StrategyFiles::hub(vike_strategy::file::scan::StrategyRoots::mine_only(
        dir.path().to_path_buf(),
    ));
    let request = portfolio(&[(RHAI_FILE, "BTCUSDT"), (RS_FILE, "ETHUSDT")]);
    let read = rust_files_of(&request, &hub).expect("routed").expect("read, never refused");
    let read: Vec<(&str, &str)> =
        read.iter().map(|(table, source)| (table.file.as_str(), &*source.text)).collect();
    assert_eq!(read, [(RHAI_FILE, RHAI), (RS_FILE, RS)]);
}

/// **Each mount runs as it runs alone, and the account is their sum**: the `.rhai` mount first (so a build handed by
/// position would reach the wrong mount), the `.rs` mount second. Its row is the row its own one-mount portfolio
/// answers through the same child, the account's trades are both mounts', each mount made 2 a unit a trade, and the
/// account holds exactly that.
#[test]
fn a_mixed_portfolio_runs_each_mount_as_it_runs_alone() {
    let store = store();
    let rhai =
        report_through_a_child(&portfolio(&[(RHAI_FILE, "BTCUSDT")]), &store, &[RHAI], Vec::new());
    let rust =
        report_through_a_child(&portfolio(&[(RS_FILE, "ETHUSDT")]), &store, &[RS], rust_build());
    let mixed = report_through_a_child(
        &portfolio(&[(RHAI_FILE, "BTCUSDT"), (RS_FILE, "ETHUSDT")]),
        &store,
        &[RHAI, RS],
        rust_build(),
    );

    let mounts = rows(&mixed);
    assert_eq!(mounts.len(), 2, "{mixed:?}");
    for (row, alone, size) in [(&mounts[0], &rhai, RHAI_SIZE), (&mounts[1], &rust, RS_SIZE)] {
        assert!(row.n_trades > 0, "the mount trades: {row:?}");
        assert_eq!(TradingResultsMount { mount: 0, ..row.clone() }, rows(alone)[0], "as alone");
        assert_eq!(row.pnl, 2.0 * size * row.n_trades as f64, "2 a unit a trade: {row:?}");
    }
    assert_eq!(mixed.n_trades, rhai.n_trades + rust.n_trades, "both mounts' trades");
    assert_eq!(mixed.final_equity, CASH + mounts[0].pnl + mounts[1].pnl, "the account");
    let unattributed = mixed.mounts.as_ref().map(|m| m.unattributed_pnl);
    assert_eq!(unattributed, Some(0.0), "every fill is a mount's");
}

/// The mixed portfolio, the `.rhai` mount first and the `.rs` mount second, run on the core (on margin: a pair's
/// spot law is one the core refuses).
fn on_the_core() -> Request {
    let Request::RunBacktest(profile) = portfolio(&[(RHAI_FILE, "BTCUSDT"), (RS_FILE, "ETHUSDT")])
    else {
        unreachable!("a portfolio is a backtest")
    };
    let core_run = "[run]\nevents = \"core\"\n\n[account]\nmargin_mode = \"Cross\"\n";
    Request::RunBacktest(profile.replace("[account]\n", core_run))
}

/// A simulator build that refuses, counting each ask in `asked`.
fn simulator_refusing(asked: &Arc<AtomicUsize>) -> StrategyFileBuild {
    let asked = Arc::clone(asked);
    Box::new(move |_params, _facts| {
        asked.fetch_add(1, Ordering::SeqCst);
        Err("the simulator's".to_string())
    })
}

/// **On the core, the `.rs` mount's build is handed ITS OWN file** (`super::loaded_strategy_files`): the `.rhai` mount
/// first, which takes no build, so a file taken by the build's position would be the `.rhai` one. The core build
/// refuses naming the file it was handed, and the run is refused naming [`RS_FILE`], the simulator's build never asked.
#[test]
fn a_mixed_portfolio_on_the_core_hands_the_rs_mount_its_own_file() {
    let asked = Arc::new(AtomicUsize::new(0));
    let core: StrategyFileBuildCore =
        Box::new(|_params, _facts, file| Err(format!("the core build of `{file}`")));
    let builds = vec![(Ok((simulator_refusing(&asked), Some(core), None)), None)];
    match answer_through_a_child(&on_the_core(), &store(), &[RHAI, RS], builds) {
        Response::Refused(refusal) => {
            let named = format!("the core build of `{RS_FILE}`");
            assert!(refusal.text.contains(&named), "{refusal:?}");
        }
        other => panic!("the core build refuses the run: {other:?}"),
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the simulator's build was asked");
}

/// **A run on the core never builds the simulator's strategy**: the `.rs` mount's simulator build refuses, and the run
/// on the core runs all the same, each mount trading, the simulator's build never asked (neither by the child's run
/// nor by what it reads before it: its kept rows' venues, `ProfileBacktest::read_kept_rows`).
#[test]
fn a_mixed_portfolio_on_the_core_runs_without_the_simulators_build() {
    let asked = Arc::new(AtomicUsize::new(0));
    let core: StrategyFileBuildCore = Box::new(|_params, _facts, _file| {
        Ok(Box::new(RoundTrips { symbol: "ETHUSDT", seen: 0 })
            as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>)
    });
    let builds = vec![(Ok((simulator_refusing(&asked), Some(core), None)), None)];
    let report = report_through_a_child(&on_the_core(), &store(), &[RHAI, RS], builds);
    let mounts = rows(&report);
    assert_eq!(mounts.len(), 2, "{report:?}");
    assert!(mounts.iter().all(|row| row.n_trades > 0), "each mount trades: {mounts:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the simulator's build was asked");
}

/// **A child runs a portfolio's script only where its builds load**: named one artifact for the `.rs` mount and its
/// build refused (what a jail that did not apply hands every build), it exits 3 before it answers, its own build the
/// only frame it wrote; a start message counting the `.rhai` mount as a `.rs` one (two builds) is refused the same way.
#[test]
fn a_mixed_portfolio_with_no_build_runs_no_script() {
    let request = portfolio(&[(RHAI_FILE, "BTCUSDT"), (RS_FILE, "ETHUSDT")]);
    let refused = |n: usize| -> Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)> {
        (0..n).map(|_| (Err(CarriedRefusal::from("no jail")), None)).collect()
    };
    let no_models = BTreeMap::<String, String>::new();
    for builds in [refused(1), refused(2)] {
        let mut input = Vec::new();
        send_build(&mut input, BUILD).expect("the hub's build");
        let first = ChildRequest {
            request: &request,
            paramscan_threads: 1,
            mounts: vec![(RHAI, &no_models), (RS, &no_models)],
            indicators: Vec::new(),
        };
        write_message_named(&mut input, &first).expect("the start message");
        let (mut said, output) = io::pipe().expect("pipe");
        let code =
            serve_child(Box::new(io::Cursor::new(input)), Box::new(output), None, BUILD, builds);
        let mut written = Vec::new();
        said.read_to_end(&mut written).expect("its output");
        assert_eq!(format!("{code:?}"), format!("{:?}", std::process::ExitCode::from(3)));
        let mut own = Vec::new();
        send_build(&mut own, BUILD).expect("a build");
        assert_eq!(written, own, "nothing but its own build");
    }
}
