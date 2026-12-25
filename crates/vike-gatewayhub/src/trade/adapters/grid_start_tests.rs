//! A mount's auto-fetch (decision 0337): a symbol the datahub holds a grid of starts at once; the ones it holds none of
//! (the mounted symbol and its declared legs) are read from the venue at once, handed over (cause `Start`) and started
//! once the datahub records them all; a venue that does not answer (typed: refused, not now, no such symbol), a datahub
//! that does not record in time and a read budget that refuses the read refuse in words naming the venue's cure, a
//! leg's as the leg's, each under the block its outcome says (`RefusalGatewayhubGridStart::start_block`), and a start
//! never delists.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{
    GridChange, GridChangeCause, GridRecorded, SymbolPropertiesRefusal, SymbolPropertiesRefusalCode,
};
use vike_model::{ArmingBlock, Contract, Instrument, SymbolProperties, Venue};
use vike_venues::BudgetClass;

use super::START_RECORD_WAIT;
use crate::budget::ledger::Budget;
use crate::budget::mode::BudgetAdmission;
use crate::budget::reads::spend_read;
use crate::refusals::{RefusalGatewayhubGridStart, RefusalGatewayhubGridStartId};
use crate::trade::adapters::grid_cells::GridCells;
use crate::trade::adapters::grid_watch::{GridRead, VenueGridReader};

fn row(raw: &str) -> Instrument {
    Instrument::new(Venue::Binance, raw, "BASE", "USDT", Contract::CryptoSpot).with_properties(
        SymbolProperties { tick_size: 0.01, step_size: 0.001, ..Default::default() },
    )
}

/// The door's refusal of a read, coded `code`.
fn refusal(code: SymbolPropertiesRefusalCode, reason: &str) -> SymbolPropertiesRefusal {
    SymbolPropertiesRefusal { code, reason: reason.to_string(), refusal_id: None }
}

/// The reads a table made of the venue: every call, and the fresh ones (a whole lane's first, a one-instrument read).
#[derive(Default)]
struct Reads {
    all: AtomicUsize,
    fresh: AtomicUsize,
}

/// A table reading binance through `answer` (counted), each symbol on the lane `lane` names (`None`: its own read),
/// over the datahub's rows `kept` (a test fills them).
fn cells_on(
    answer: impl Fn(&str) -> Result<Option<Instrument>, SymbolPropertiesRefusal> + Send + Sync + 'static,
    lane: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
) -> (Arc<GridCells>, Arc<Mutex<Vec<Instrument>>>, Arc<Reads>) {
    let cells = Arc::new(GridCells::default());
    let kept: Arc<Mutex<Vec<Instrument>>> = Arc::default();
    let rows = Arc::clone(&kept);
    cells.kept_from(Arc::new(move |_: Venue, symbol: &str, _: Option<&str>| {
        rows.lock().expect("rows").iter().find(|row| row.raw_symbol == symbol).cloned()
    }));
    let reads = Arc::new(Reads::default());
    let counted = Arc::clone(&reads);
    cells.read_with(
        Venue::Binance,
        VenueGridReader {
            read: Arc::new(move |symbol: &str, fresh: bool| {
                counted.all.fetch_add(1, Ordering::SeqCst);
                if fresh {
                    counted.fresh.fetch_add(1, Ordering::SeqCst);
                }
                answer(symbol).map(|read| {
                    read.map(|row| GridRead {
                        grid: row.properties,
                        engine: Some(row.properties),
                        row: Some(row),
                    })
                })
            }),
            lane: Arc::new(lane),
        },
    );
    (cells, kept, reads)
}

/// [`cells_on`] with every symbol read alone.
fn cells(
    answer: impl Fn(&str) -> Result<Option<Instrument>, SymbolPropertiesRefusal> + Send + Sync + 'static,
) -> (Arc<GridCells>, Arc<Mutex<Vec<Instrument>>>, Arc<Reads>) {
    cells_on(answer, |_| None)
}

/// A datahub that records every difference handed to `cells` (writes its row into `kept`, then answers), until it has
/// recorded `n` of them or a few seconds passed.
fn datahub(
    cells: &Arc<GridCells>,
    kept: &Arc<Mutex<Vec<Instrument>>>,
    n: usize,
) -> std::thread::JoinHandle<Vec<GridChange>> {
    let (cells, kept) = (Arc::clone(cells), Arc::clone(kept));
    std::thread::spawn(move || {
        let (mut recorded, until) = (Vec::new(), Instant::now() + Duration::from_secs(10));
        while recorded.len() < n && Instant::now() < until {
            for (_, change) in cells.unrecorded(0) {
                kept.lock().expect("rows").push(change.row.clone().expect("the venue's row"));
                cells.recorded(&GridRecorded {
                    venue: change.venue,
                    symbol: change.symbol.clone(),
                    stamp: 1,
                });
                recorded.push(change);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        recorded
    })
}

/// **A symbol the datahub holds a row of starts at once**, the venue asked nothing; a venue this table reads no grid
/// of is not asked either.
#[test]
fn a_kept_symbol_starts_at_once_and_asks_the_venue_nothing() {
    let (cells, kept, reads) = cells(|symbol| Ok(Some(row(symbol))));
    kept.lock().expect("rows").extend([row("ETHUSDT"), row("BTCUSDT")]);
    assert_eq!(
        cells.grids_at_start(Venue::Binance, "ETHUSDT", &["BTCUSDT"], START_RECORD_WAIT),
        Ok(())
    );
    assert_eq!(cells.grids_at_start(Venue::Okx, "BTCUSDT.P", &[], START_RECORD_WAIT), Ok(()));
    assert_eq!(reads.all.load(Ordering::SeqCst), 0, "no venue read");
    assert!(cells.unrecorded(0).is_empty(), "nothing handed over");
}

/// **A symbol with no row is read from the venue, handed to the datahub as a `Start` difference, and the start waits
/// for its record** (the datahub writes the row, then answers).
#[test]
fn a_symbol_with_no_row_starts_once_the_datahub_records_the_venues_read() {
    let (cells, kept, reads) = cells(|symbol| Ok(Some(row(symbol))));
    let datahub = datahub(&cells, &kept, 1);
    assert_eq!(cells.grids_at_start(Venue::Binance, "SOLUSDT", &[], START_RECORD_WAIT), Ok(()));
    let change = datahub.join().expect("the datahub").remove(0);
    assert_eq!((change.venue, change.symbol.as_str()), (Venue::Binance, "SOLUSDT"));
    assert_eq!(change.cause, GridChangeCause::Start, "a mount's auto-fetch");
    assert_eq!(reads.all.load(Ordering::SeqCst), 1, "one one-instrument read");
    assert!(cells.unrecorded(0).is_empty(), "recorded: the window is over");
}

/// **The mounted symbol and every missing leg are read at once and started under one deadline**: the symbols of a
/// whole lane share its one read (one fresh read, one budget token), each symbol the venue answers alone is read alone,
/// and the start waits for the datahub's record of all of them.
#[test]
fn several_missing_symbols_are_read_at_once_one_token_a_read_and_start_together() {
    let (cells, kept, reads) = cells_on(
        |symbol| Ok(Some(row(symbol))),
        |symbol| symbol.ends_with(".P").then(|| "binance.P".to_string()),
    );
    let budget = Arc::new(Budget::new());
    cells.spend_on(Arc::clone(&budget));
    let datahub = datahub(&cells, &kept, 4);
    let legs = ["ETHUSDT.P", "SOLUSDT", "XRPUSDT"];
    assert_eq!(cells.grids_at_start(Venue::Binance, "BTCUSDT.P", &legs, START_RECORD_WAIT), Ok(()));
    let mut recorded: Vec<String> =
        datahub.join().expect("the datahub").into_iter().map(|c| c.symbol).collect();
    recorded.sort();
    assert_eq!(recorded, ["BTCUSDT.P", "ETHUSDT.P", "SOLUSDT", "XRPUSDT"]);
    assert_eq!(reads.fresh.load(Ordering::SeqCst), 3, "the lane's one read and two alone");
    assert_eq!(reads.all.load(Ordering::SeqCst), 4, "every symbol answered");
    let snapshot = budget.snapshot(Instant::now());
    let tokens = snapshot.lines.iter().map(|line| line.counted).sum::<u64>() + snapshot.unmetered;
    assert_eq!(tokens, 3, "one token per venue read: {snapshot:?}");
}

/// **A venue that does not answer refuses the start, typed**, in words naming the symbol, why and the refresh, with
/// nothing handed over: a read refused for a reason that lasts, one that cannot be had now (a silence: asked again on
/// the backoff), and a venue that lists no such symbol (final: never asked again on the backoff). A row the datahub
/// holds with no usable grid is never delisted by a start. For a declared leg the refusal is the leg's, showing the
/// wrapped refusal's one id.
#[test]
fn a_venue_that_does_not_answer_refuses_the_start_typed_and_never_delists() {
    use SymbolPropertiesRefusalCode::{ListUnavailable, NoInstrument};
    let cases = [
        (
            Err(refusal(ListUnavailable, "binance: the list could not be read: connection reset")),
            RefusalGatewayhubGridStartId::VenueNotNow,
            ArmingBlock::VenueUnreachable,
            "connection reset",
        ),
        (
            Err(refusal(NoInstrument, "binance: no instrument SOLUSDT in the venue's list")),
            RefusalGatewayhubGridStartId::VenueRefused,
            ArmingBlock::NoGrid,
            "no instrument SOLUSDT",
        ),
        (
            Ok(None),
            RefusalGatewayhubGridStartId::VenueNotListed,
            ArmingBlock::NoGrid,
            "live list, which a demo account trades on too (decision 0337 item 1), lists no SOLUSDT",
        ),
    ];
    for (answer, id, block, says) in cases {
        let (cells, kept, _) = cells(move |_| answer.clone());
        kept.lock()
            .expect("rows")
            .push(row("SOLUSDT").with_properties(SymbolProperties::default()));
        let refusal = cells
            .grids_at_start(Venue::Binance, "SOLUSDT", &[], START_RECORD_WAIT)
            .expect_err("no grid to start on");
        assert_eq!(refusal.shown_id(), id.word(), "{refusal:?}");
        assert_eq!(refusal.start_block(), block, "{refusal:?}");
        let words = refusal.to_string();
        assert!(words.contains(says) && words.contains("SOLUSDT"), "{words}");
        assert!(words.contains("vike-trader data catalog refresh --venue binance"), "{words}");
        assert!(cells.unrecorded(0).is_empty(), "nothing handed over, no delisting: {words}");
    }
    assert_eq!(
        RefusalGatewayhubGridStartId::VenueNotNow.failure_outcome(),
        vike_utility::errors::FailureOutcome::NotNow
    );
    let (cells, kept, _) = cells(|symbol| Ok((symbol != "SOLUSDT").then(|| row(symbol))));
    kept.lock().expect("rows").push(row("BTCUSDT"));
    let refusal = cells
        .grids_at_start(Venue::Binance, "BTCUSDT", &["ETHUSDT", "SOLUSDT"], START_RECORD_WAIT)
        .expect_err("a leg the venue does not list");
    let RefusalGatewayhubGridStart::LegNoGrid { leg, refusal: inner } = &refusal else {
        panic!("the leg's refusal: {refusal:?}");
    };
    assert_eq!(leg, "SOLUSDT");
    assert!(matches!(**inner, RefusalGatewayhubGridStart::VenueNotListed { .. }), "{inner:?}");
    assert_eq!(refusal.shown_id(), RefusalGatewayhubGridStartId::VenueNotListed.word());
    assert_eq!(
        refusal.start_block(),
        ArmingBlock::NoGrid,
        "the leg's own outcome: the venue lists no such symbol"
    );
    let rendered = refusal.rendered();
    assert!(
        rendered.starts_with(
            "error [gatewayhub.grid_start.venue_not_listed]: the declared leg SOLUSDT: "
        ),
        "{rendered}"
    );
}

/// **A record that lands just after the start refused starts the account on the next backoff try** (`not_recorded` is
/// `NotNow`): the datahub records the row 25 ms after the refusal, a moment no watch of the kept list may see, and the
/// next try finds the row kept, so it asks the venue nothing more and starts.
#[test]
fn a_record_landing_after_the_refusal_starts_the_account_on_the_next_try() {
    let (cells, kept, reads) = cells(|symbol| Ok(Some(row(symbol))));
    let refusal = cells
        .grids_at_start(Venue::Binance, "SOLUSDT", &[], Duration::from_millis(50))
        .expect_err("not recorded in time");
    assert!(matches!(refusal, RefusalGatewayhubGridStart::NotRecorded { .. }), "{refusal:?}");
    assert_eq!(refusal.start_block(), ArmingBlock::VenueUnreachable, "the backoff asks again");
    std::thread::sleep(Duration::from_millis(25));
    let late = datahub(&cells, &kept, 1);
    assert_eq!(late.join().expect("the datahub").len(), 1, "recorded after the refusal");
    assert_eq!(cells.grids_at_start(Venue::Binance, "SOLUSDT", &[], START_RECORD_WAIT), Ok(()));
    assert_eq!(reads.all.load(Ordering::SeqCst), 1, "the next try reads nothing: the row is kept");
}

/// **A datahub that does not record within the bound refuses the start** in words that say so; the differences stay
/// handed over, so a datahub that comes back records them. Two missing legs wait under the ONE deadline.
#[test]
fn a_datahub_that_does_not_record_in_time_refuses_and_the_difference_stays() {
    let (cells, kept, _) = cells(|symbol| Ok(Some(row(symbol))));
    let refusal = cells
        .grids_at_start(Venue::Binance, "SOLUSDT", &[], Duration::from_millis(50))
        .expect_err("not recorded");
    assert!(matches!(refusal, RefusalGatewayhubGridStart::NotRecorded { .. }), "{refusal:?}");
    assert_eq!(refusal.start_block(), ArmingBlock::VenueUnreachable, "asked again on the backoff");
    let words = refusal.to_string();
    assert!(words.contains("datahub did not record"), "{words}");
    assert!(words.contains("vike-trader data catalog refresh --venue binance"), "{words}");
    assert_eq!(cells.unrecorded(0).len(), 1, "still handed over: the next stream sends it");

    kept.lock().expect("rows").push(row("SOLUSDT"));
    let refusal = cells
        .grids_at_start(
            Venue::Binance,
            "SOLUSDT",
            &["ETHUSDT", "XRPUSDT"],
            Duration::from_millis(50),
        )
        .expect_err("the legs are not recorded");
    assert!(
        matches!(
            &refusal,
            RefusalGatewayhubGridStart::LegNoGrid { refusal: inner, .. }
                if matches!(**inner, RefusalGatewayhubGridStart::NotRecorded { .. })
        ),
        "{refusal:?}"
    );
    let waiting = cells.unrecorded(0).into_iter().filter(|(_, c)| c.symbol != "SOLUSDT").count();
    assert_eq!(waiting, 2, "both legs handed over");
}

/// **A read this daemon's own budget refused asked the venue nothing, and says so**: never "the venue did not answer".
#[test]
fn a_refused_budget_token_is_never_the_venues_silence() {
    let (cells, _, reads) = cells(|symbol| Ok(Some(row(symbol))));
    let budget = Arc::new(Budget::enforcing());
    let now = Instant::now();
    let drained = (0..1_000_000).any(|_| {
        spend_read(&budget, "binance", "SOLUSDT", BudgetClass::Bulk, 1, now)
            == BudgetAdmission::Refuse
    });
    assert!(drained, "binance's spot reads are metered");
    cells.spend_on(budget);
    let refusal = cells
        .grids_at_start(Venue::Binance, "SOLUSDT", &[], START_RECORD_WAIT)
        .expect_err("the budget refused the read");
    assert!(matches!(refusal, RefusalGatewayhubGridStart::BudgetRefused { .. }), "{refusal:?}");
    let words = refusal.to_string();
    assert!(!words.contains("did not answer") && words.contains("read budget"), "{words}");
    assert_eq!(refusal.start_block(), ArmingBlock::VenueUnreachable, "asked again on the backoff");
    assert_eq!(
        RefusalGatewayhubGridStartId::BudgetRefused.failure_outcome(),
        vike_utility::errors::FailureOutcome::NotNow
    );
    assert_eq!(reads.all.load(Ordering::SeqCst), 0, "the venue was not asked");
}

/// **A slot the one window ended before is not read, and says so** (M-1): the first read runs past the deadline, the
/// second is never begun, and the start is refused as not read in time, asked again on the backoff.
#[test]
fn a_symbol_the_window_ended_before_is_not_read_and_is_asked_again() {
    let (cells, _, reads) = cells(|symbol| {
        std::thread::sleep(Duration::from_millis(120));
        Ok(Some(row(symbol)))
    });
    let refusal = cells
        .grids_at_start(Venue::Binance, "SOLUSDT", &["XRPUSDT"], Duration::from_millis(50))
        .expect_err("the window ended");
    let RefusalGatewayhubGridStart::LegNoGrid { leg, refusal: inner } = &refusal else {
        panic!("the leg's refusal: {refusal:?}");
    };
    assert_eq!(leg, "XRPUSDT");
    assert!(matches!(**inner, RefusalGatewayhubGridStart::NotReadInTime { .. }), "{inner:?}");
    assert_eq!(refusal.start_block(), ArmingBlock::VenueUnreachable, "asked again on the backoff");
    assert_eq!(reads.all.load(Ordering::SeqCst), 1, "the second read never began");
}

/// **Each venue's words name the cure that works for it**: its catalog refresh where the datahub reads its list, the
/// operator's row where it publishes none (alpaca, ibkr).
#[test]
fn the_cure_is_the_venues_own() {
    use super::cure_of;
    use crate::refusals::NoteGatewayhubGridCure;
    for venue in [Venue::Binance, Venue::Oanda, Venue::Ig, Venue::Fxcm, Venue::Dukascopy] {
        assert_eq!(cure_of(venue), NoteGatewayhubGridCure::CatalogRefresh { venue }, "{venue}");
    }
    for venue in [Venue::Alpaca, Venue::Ibkr] {
        assert_eq!(cure_of(venue), NoteGatewayhubGridCure::OperatorRow { venue }, "{venue}");
        let words = cure_of(venue).to_string();
        assert!(
            words.contains(&format!("vike-trader data instruments add --venue {venue}")),
            "{words}"
        );
        assert!(!words.contains("catalog refresh"), "{words}");
    }
}

#[path = "grid_start_tests/account_venues.rs"]
mod account_venues;
