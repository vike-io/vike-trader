//! **`operator_instrument_list`: one venue's row per write, the others untouched, and a box with no store refused**
//! — through the public writer and reader.

use vike_model::{Contract, Instrument};
use vike_secrets::StoreErrorKind;
use vike_secrets::operator_instrument_list::{
    OperatorInstrumentList, read_operator_instrument_lists, write_operator_instrument_list,
};

use crate::support::Fixture;

fn list(venue: &str, n: usize) -> OperatorInstrumentList {
    OperatorInstrumentList {
        venue: venue.into(),
        fetched: "2026-11-12".into(),
        qualifier: "demo".into(),
        instruments: (0..n)
            .map(|i| {
                let typed = vike_model::Venue::from_word(venue).expect("a venue word");
                Instrument::new(typed, format!("SYM{i}"), "AAA", "USD", Contract::CryptoSpot)
            })
            .collect(),
    }
}

#[test]
fn a_write_replaces_one_venue_and_leaves_the_others() {
    let fx = Fixture::initialised();
    assert!(read_operator_instrument_lists(fx.dir()).expect("read").0.is_empty(), "starts empty");

    write_operator_instrument_list(fx.dir(), &list("alpaca", 3)).expect("alpaca");
    write_operator_instrument_list(fx.dir(), &list("oanda", 2)).expect("oanda");
    // A second writer of ANOTHER venue's list, then of alpaca again: neither erases the other.
    let mut newer = list("alpaca", 5);
    newer.fetched = "2026-11-13".into();
    write_operator_instrument_list(fx.dir(), &newer).expect("alpaca again");

    let back = read_operator_instrument_lists(fx.dir()).expect("read").0;
    assert_eq!(back, vec![newer, list("oanda", 2)], "one row per venue, in first-written order");
}

#[test]
fn an_empty_list_is_a_row() {
    let fx = Fixture::initialised();
    write_operator_instrument_list(fx.dir(), &list("ctrader", 0)).expect("a measured zero");
    assert_eq!(read_operator_instrument_lists(fx.dir()).expect("read").0, vec![list("ctrader", 0)]);
}

#[test]
fn no_store_is_refused_and_none_is_created() {
    let fx = Fixture::empty();
    let err = write_operator_instrument_list(fx.dir(), &list("alpaca", 1)).expect_err("no store");
    assert!(matches!(err.kind, StoreErrorKind::NoSettingsDatabase), "{err}");
    assert!(!fx.db().exists(), "nothing created the database");
    assert!(read_operator_instrument_lists(fx.dir()).expect("no store reads empty").0.is_empty());
}

#[test]
fn a_venue_off_the_roster_is_refused() {
    let fx = Fixture::initialised();
    write_operator_instrument_list(fx.dir(), &list("user", 1)).expect_err("no venue row");
    assert!(read_operator_instrument_lists(fx.dir()).expect("read").0.is_empty());
}

/// **An instrument that does not read costs that instrument, not the store**: an element of alpaca's list that no
/// longer reads is left out of the list and handed back with its venue and index, the list keeps its other
/// instruments, and a venue whose stored value is no JSON array is left out whole (one entry with no index) while
/// every other venue still reads.
#[test]
fn an_instrument_that_does_not_read_is_handed_back_and_the_rest_read() {
    let fx = Fixture::initialised();
    write_operator_instrument_list(fx.dir(), &list("alpaca", 3)).expect("alpaca");
    write_operator_instrument_list(fx.dir(), &list("oanda", 2)).expect("oanda");
    write_operator_instrument_list(fx.dir(), &list("ctrader", 1)).expect("ctrader");
    fx.conn()
        .execute(
            "UPDATE operator_instrument_list SET instruments = \
             json_set(instruments, '$[1].contract', 'no such contract') \
             WHERE venue_id = (SELECT id FROM venue WHERE name = 'alpaca')",
            [],
        )
        .expect("plant an element that does not read");
    fx.conn()
        .execute(
            "UPDATE operator_instrument_list SET instruments = '{ not json' \
             WHERE venue_id = (SELECT id FROM venue WHERE name = 'ctrader')",
            [],
        )
        .expect("corrupt a venue's row by hand");
    let (lists, unread) = read_operator_instrument_lists(fx.dir()).expect("the store reads");
    let mut alpaca = list("alpaca", 3);
    alpaca.instruments.remove(1);
    assert_eq!(
        lists,
        vec![alpaca, list("oanda", 2)],
        "the rest of alpaca, oanda whole, no ctrader"
    );
    let named: Vec<_> = unread.iter().map(|u| (u.venue.as_deref(), u.index)).collect();
    assert_eq!(named, [(Some("alpaca"), Some(1)), (Some("ctrader"), None)]);
    assert_eq!(unread[0].raw_symbol.as_deref(), Some("SYM1"));
}
