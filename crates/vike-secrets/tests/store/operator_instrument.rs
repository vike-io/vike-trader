//! **`operator_instrument`: one instrument per row, replaced by its venue's own name, removed by that name or by the
//! typed word, and a box with no store refused** — through the public writers and reader.

use vike_model::{Contract, ContractFx, ContractPredictionOutcome, Instrument, PolymarketTokenId};
use vike_secrets::StoreErrorKind;
use vike_secrets::operator_instrument::{
    OperatorInstrument, delete_operator_instrument, read_operator_instruments,
    write_operator_instrument,
};
use vike_secrets::operator_instrument_list::{
    OperatorInstrumentList, write_operator_instrument_list,
};

use crate::support::Fixture;

fn fx_contract() -> Contract {
    Contract::Fx(ContractFx { pip_size: None, lot_size: None, swap_long: None, swap_short: None })
}

fn row(venue: &str, asked: &str, raw: &str) -> OperatorInstrument {
    OperatorInstrument {
        asked: asked.into(),
        added: "2026-11-13".into(),
        instrument: Instrument::new(
            vike_model::Venue::from_word(venue).expect("a venue word"),
            raw,
            "EUR",
            "USD",
            fx_contract(),
        ),
    }
}

#[test]
fn a_row_is_replaced_by_its_venue_name_and_removed_by_either_name() {
    let fx = Fixture::initialised();
    assert!(read_operator_instruments(fx.dir()).expect("read").0.is_empty(), "starts empty");

    write_operator_instrument(fx.dir(), &row("ig", "EURUSD", "CS.D.EURUSD.MINI.IP")).expect("ig");
    write_operator_instrument(fx.dir(), &row("dukascopy", "AAPL", "AAPL.US/USD")).expect("duka");
    // The same instrument again, typed another way: ONE row, the newer word.
    let again = row("ig", "EUR/USD", "CS.D.EURUSD.MINI.IP");
    write_operator_instrument(fx.dir(), &again).expect("ig again");
    assert_eq!(
        read_operator_instruments(fx.dir()).expect("read").0,
        vec![again, row("dukascopy", "AAPL", "AAPL.US/USD")],
        "one row per (venue, raw_symbol), in first-added order"
    );

    // By the typed word, then by the venue's own name; another venue's row of the same word is not touched.
    assert!(delete_operator_instrument(fx.dir(), "ig", "EUR/USD").expect("by the word"));
    assert!(!delete_operator_instrument(fx.dir(), "ig", "AAPL").expect("not ig's"));
    assert!(delete_operator_instrument(fx.dir(), "dukascopy", "AAPL.US/USD").expect("by name"));
    assert!(read_operator_instruments(fx.dir()).expect("read").0.is_empty());
}

#[test]
fn a_catalog_refresh_of_the_venue_list_touches_no_row_added_by_hand() {
    let fx = Fixture::initialised();
    write_operator_instrument(fx.dir(), &row("alpaca", "SPY", "SPY")).expect("by hand");
    let list = OperatorInstrumentList {
        venue: "alpaca".into(),
        fetched: "2026-11-13".into(),
        qualifier: "demo".into(),
        instruments: Vec::new(),
    };
    write_operator_instrument_list(fx.dir(), &list).expect("the whole-row refresh writer");
    assert_eq!(
        read_operator_instruments(fx.dir()).expect("read").0,
        vec![row("alpaca", "SPY", "SPY")]
    );
}

#[test]
fn no_store_is_refused_and_none_is_created() {
    let fx = Fixture::empty();
    let err = write_operator_instrument(fx.dir(), &row("ig", "EURUSD", "CS.D.EURUSD.MINI.IP"))
        .expect_err("no store");
    assert!(matches!(err.kind, StoreErrorKind::NoSettingsDatabase), "{err}");
    let err = delete_operator_instrument(fx.dir(), "ig", "EURUSD").expect_err("no store");
    assert!(matches!(err.kind, StoreErrorKind::NoSettingsDatabase), "{err}");
    assert!(!fx.db().exists(), "nothing created the database");
    assert!(read_operator_instruments(fx.dir()).expect("no store reads empty").0.is_empty());
}

#[test]
fn a_venue_off_the_roster_is_refused() {
    let fx = Fixture::initialised();
    write_operator_instrument(fx.dir(), &row("user", "X", "X")).expect_err("no venue row");
    assert!(read_operator_instruments(fx.dir()).expect("read").0.is_empty());
}

/// **A row that does not read costs that row, not the store**: a polymarket row whose token id is no canonical decimal
/// word (written before the id was typed) and a row that is no JSON are left out and handed back beside the rows, each
/// with its venue and `raw_symbol`, and the good row still reads.
#[test]
fn a_row_that_does_not_read_is_handed_back_and_the_rest_read() {
    let fx = Fixture::initialised();
    let outcome = |raw: &str| OperatorInstrument {
        asked: raw.into(),
        added: "2026-11-29".into(),
        instrument: Instrument::new(
            vike_model::Venue::Polymarket,
            raw,
            "Yes",
            "USDC",
            Contract::PredictionOutcome(ContractPredictionOutcome {
                condition_id: "0xc".into(),
                outcome: "Yes".into(),
                token_id: PolymarketTokenId::from_word("123").unwrap(),
                resolution_ms: None,
                neg_risk: None,
            }),
        ),
    };
    write_operator_instrument(fx.dir(), &outcome("123")).expect("polymarket");
    write_operator_instrument(fx.dir(), &outcome("456")).expect("polymarket");
    write_operator_instrument(fx.dir(), &row("ig", "EURUSD", "CS.D.EURUSD.MINI.IP")).expect("ig");
    fx.conn()
        .execute(
            "UPDATE operator_instrument SET instrument = replace(instrument, '\"token_id\":\"123\"', \
             '\"token_id\":\"0123\"') WHERE raw_symbol = '456'",
            [],
        )
        .expect("plant a non-canonical token id");
    fx.conn()
        .execute(
            "UPDATE operator_instrument SET instrument = '{ not json' WHERE raw_symbol = '123'",
            [],
        )
        .expect("corrupt a row by hand");
    let (rows, unread) = read_operator_instruments(fx.dir()).expect("the store reads");
    assert_eq!(rows, vec![row("ig", "EURUSD", "CS.D.EURUSD.MINI.IP")], "the good row reads");
    let named: Vec<_> =
        unread.iter().map(|u| (u.venue.as_deref(), u.raw_symbol.as_deref())).collect();
    assert_eq!(named, [(Some("polymarket"), Some("123")), (Some("polymarket"), Some("456"))]);
    assert!(unread[1].error.contains("leading zero"), "{}", unread[1]);
}
