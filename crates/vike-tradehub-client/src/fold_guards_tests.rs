use super::{off_default_contracts, off_dollar_ledgers};
use vike_execution::{CoreSnapshot, VenueBlock};
use vike_model::Venue;

/// The snapshot's blocks name the off-dollar ledgers: the dollar group (an EMPTY `ledger_currency`) names none.
#[test]
fn the_off_dollar_ledgers_are_the_blocks_whose_group_is_not_the_dollar() {
    let block = |venue: Venue, currency: &str| VenueBlock {
        venue,
        ledger_currency: currency.into(),
        ..VenueBlock::default()
    };
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    assert!(off_dollar_ledgers(&snapshot).is_empty());
    snapshot.portfolio.venues =
        vec![block(Venue::Binance, ""), block(Venue::Fxcm, "EUR"), block(Venue::Fxcm, "EUR")];
    assert_eq!(off_dollar_ledgers(&snapshot), vec![(Venue::Fxcm, "EUR".to_string())]);
}

/// Every non-default row of every block, each `(venue, symbol)` once; a default row and a block with none name
/// nothing.
#[test]
fn the_off_default_contracts_are_the_non_default_rows_each_once() {
    use vike_model::ContractValue;
    let values = [
        ("BTC-PERPETUAL".to_string(), ContractValue::inverse(10.0)),
        ("ETH-PERPETUAL".to_string(), ContractValue::linear(1.0)),
    ];
    let deribit = VenueBlock {
        venue: Venue::Deribit,
        contract_values: std::sync::Arc::new(values.into_iter().collect()),
        ..VenueBlock::default()
    };
    let mut snapshot =
        CoreSnapshot::empty("deribit", "BTC-PERPETUAL", vike_order_sessions::test_support::table());
    assert!(off_default_contracts(&snapshot).is_empty());
    snapshot.portfolio.venues = vec![deribit.clone(), deribit, VenueBlock::default()];
    assert_eq!(
        off_default_contracts(&snapshot),
        vec![(Venue::Deribit, "BTC-PERPETUAL".into(), ContractValue::inverse(10.0))]
    );
}
