//! The instrument grid: what each row's own precision becomes, what a garbage row becomes (nothing, with a
//! sentence), how a price and a unit count are written on it, and that an order's grid is only ever a lent one.
//!
//! ⚠ **Docs-shaped, not captured.** The payload below follows OANDA's documentation of
//! `GET /v3/accounts/{id}/instruments` (<https://developer.oanda.com/rest-live-v20/account-ep/>) and of the
//! `Instrument` object (<https://developer.oanda.com/rest-live-v20/primitives-df/>): the precisions are the
//! documented examples (5 for `EUR_USD`, 3 for `USD_JPY` and the other JPY pairs); no practice-account
//! response has been recorded, and the invented instruments (`NEGPR_USD` ...) exist only to be garbage.

use serde_json::{Value, json};

use super::*;
use crate::catalog::parse_instruments;
use crate::test_support::{currency, row};

fn payload() -> Value {
    json!({ "instruments": [
        currency("EUR_USD", 5),
        currency("AUD_USD", 5),
        currency("GBP_USD", 5),
        currency("NZD_USD", 5),
        currency("USD_JPY", 3),
        currency("EUR_JPY", 3),
        currency("GBP_JPY", 3),
        row("XAU_USD", "METAL", Some(json!(3)), json!(2)),
        row("XAG_USD", "METAL", Some(json!(5)), json!(0)),
        row("SPX500_USD", "CFD", Some(json!(1)), json!(1)),
        row("NEGPR_USD", "CURRENCY", Some(json!(-1)), json!(0)),
        row("STRPR_USD", "CURRENCY", Some(json!("5")), json!(0)),
        row("BIGPR_USD", "CURRENCY", Some(json!(12)), json!(0)),
        row("NOPR_USD", "CURRENCY", None, json!(0)),
        row("NEGUN_USD", "CURRENCY", Some(json!(5)), json!(-1)),
        row("STRUN_USD", "CURRENCY", Some(json!(5)), json!("0")),
    ]})
}

/// `name`'s row of [`payload`] as the exec client takes it once it is lent: on OANDA's decimals, or the refusal.
fn grid(name: &str) -> Result<InstrumentGrid, RefusalOandaOrder> {
    let row = parse_instruments(&payload())
        .into_iter()
        .find(|row| row.raw_symbol == name)
        .unwrap_or_else(|| panic!("{name} is in the payload"));
    InstrumentGrid::from_properties(&row.properties)
        .map_err(|why| RefusalOandaOrder::GridRow { instrument: row.raw_symbol, why })
}

fn dp(name: &str) -> (u32, u32) {
    let g = grid(name).unwrap_or_else(|e| panic!("{name}: {e}"));
    (g.price_decimals(), g.unit_decimals())
}

/// A grid built the way the exec loop builds it: from the properties a catalog row states.
fn on(tick: f64, step: f64) -> InstrumentGrid {
    InstrumentGrid::from_properties(&SymbolProperties {
        tick_size: tick,
        step_size: step,
        ..Default::default()
    })
    .expect("a power-of-ten grid")
}

#[test]
fn each_instrument_gets_the_precision_its_own_row_states() {
    for name in ["EUR_USD", "AUD_USD", "GBP_USD", "NZD_USD"] {
        assert_eq!(dp(name), (5, 0), "{name}");
    }
    for name in ["USD_JPY", "EUR_JPY", "GBP_JPY"] {
        assert_eq!(dp(name), (3, 0), "{name}: a JPY pair is three decimals");
    }
    // The units precision is read too, though only a currency pair is admitted at the door today.
    assert_eq!(dp("XAU_USD"), (3, 2));
    assert_eq!(dp("SPX500_USD"), (1, 1));
}

/// **Fail closed.** A row whose precision is a string, negative, beyond the believed range or absent has
/// NO grid, and says which instrument and which field; nothing falls back to five decimals.
#[test]
fn a_garbage_precision_has_no_grid_and_the_sentence_names_it() {
    for (name, field) in [
        ("NEGPR_USD", "displayPrecision"),
        ("STRPR_USD", "displayPrecision"),
        ("BIGPR_USD", "displayPrecision"),
        ("NOPR_USD", "displayPrecision"),
        ("NEGUN_USD", "tradeUnitsPrecision"),
        ("STRUN_USD", "tradeUnitsPrecision"),
    ] {
        let why = grid(name).expect_err(name).to_string();
        assert!(
            why.starts_with(&format!("oanda: {name}: ")) && why.contains(field),
            "{name}: {why}"
        );
    }
}

/// OANDA refuses a price with more decimals than `displayPrecision`, so the text has EXACTLY that many.
#[test]
fn a_price_is_written_with_exactly_display_precision_decimals() {
    let eur = grid("EUR_USD").expect("EUR_USD");
    let jpy = grid("USD_JPY").expect("USD_JPY");
    assert_eq!(eur.price(1.09), "1.09000");
    assert_eq!(eur.price(1.0), "1.00000");
    assert_eq!(jpy.price(150.123), "150.123");
    assert_eq!(jpy.price(150.0), "150.000");
    assert_eq!(jpy.price(99.5), "99.500");
}

/// **The writer keeps no grid law** (the gate's is the one, `GridBookLent::put_on_grid`): a grid point as the law
/// hands it over is written as itself, whether the product `(x / tick).round() * tick` landed on the decimal's own
/// f64 or the ULP above it, and an order is written at the tick the gate's law put it on for its side, never another.
#[test]
fn the_writer_writes_the_laws_grid_point_as_itself() {
    let jpy = on(0.001, 1.0);
    let product = 150_123_f64 * 0.001_f64;
    for price in [product, f64::from_bits(product.to_bits() + 1)] {
        assert_eq!(jpy.price(price), "150.123", "{price:?}");
    }
    let eur = on(0.00001, 1.0);
    let mut sell = vike_model::OrderRequest {
        side: -1,
        qty: 2.5,
        price: Some(1.083_331),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    };
    let lent = SymbolProperties { tick_size: 0.00001, step_size: 1.0, ..Default::default() };
    vike_risk::put_order_on_grid(&mut sell, &lent);
    let price = sell.price.expect("a limit");
    assert_eq!(eur.price(price), "1.08334", "the SELL's tick in its favour, up: the gate's law");
    assert_eq!(
        eur.units(sell.side, sell.qty).as_deref(),
        Some("-2"),
        "the lot half to even, not away from zero"
    );
}

#[test]
fn units_are_whole_for_a_currency_pair_and_fractional_where_the_row_says_so() {
    let whole = grid("EUR_USD").expect("EUR_USD");
    assert_eq!(whole.units(1, 1000.0).as_deref(), Some("1000"));
    assert_eq!(whole.units(-1, 1000.0).as_deref(), Some("-1000"));
    assert_eq!(whole.units(1, 0.0), None, "nothing");
    assert_eq!(whole.units(-1, 0.0), None);
    assert_eq!(whole.units(1, f64::NAN), None);

    let tenths = on(0.001, 0.1);
    assert_eq!(tenths.units(1, 1.3).as_deref(), Some("1.3"));
    assert_eq!(tenths.units(-1, 1.3).as_deref(), Some("-1.3"));
    assert_eq!(tenths.units(1, 2.0).as_deref(), Some("2.0"));
    assert_eq!(
        tenths.units(1, 3.0 * 0.1).as_deref(),
        Some("0.3"),
        "a lot multiple's f64 is its decimal"
    );
    assert_eq!(on(0.01, 0.001).units(-1, 0.013).as_deref(), Some("-0.013"));
}

/// The door's fence over the SAME rows: a currency pair is admitted on its own price grid, whole units
/// only; a metal or CFD keeps the old five-decimal rule; garbage has no grid at the door either.
#[test]
fn the_door_admits_a_currency_pair_on_its_own_grid_and_keeps_the_old_rule_for_the_rest() {
    let rows = parse_instruments(&payload());
    let listed = |name: &str| rows.iter().find(|r| r.raw_symbol == name).expect(name);
    let refusal = |name: &str| {
        let r = listed(name);
        grid_refusal(name, r.contract_type.as_deref(), &r.properties)
    };
    for name in ["EUR_USD", "AUD_USD", "USD_JPY", "EUR_JPY", "GBP_JPY"] {
        assert_eq!(refusal(name), None, "{name}");
    }
    // metals and CFDs: the old rule, the old words
    for name in ["XAU_USD", "SPX500_USD"] {
        let tick = listed(name).properties.tick_size;
        let refused = RefusalOandaProperties::GridNotLegacy { symbol: name.into(), tick };
        assert_eq!(refusal(name), Some(refused.carried()), "{name}");
    }
    assert_eq!(
        refusal("XAG_USD"),
        None,
        "five decimals, whole units: admitted before, admitted now"
    );
    // garbage: a negative or out-of-range displayPrecision is named; an absent or string one has a zero tick
    for name in ["NEGPR_USD", "BIGPR_USD"] {
        let tick = listed(name).properties.tick_size;
        let refused = RefusalOandaProperties::GridNotDecimal { symbol: name.into(), tick };
        assert_eq!(refusal(name), Some(refused.carried()), "{name}");
    }
    for name in ["STRPR_USD", "NOPR_USD"] {
        assert!(refusal(name).is_some(), "{name}: no tick is never an admission");
    }
    assert!(refusal("NEGUN_USD").is_some() && refusal("STRUN_USD").is_some());
}

/// The door and the exec client read ONE rule: a currency pair the door admits always has an exec grid with
/// whole units and the very decimals the door's tick states.
#[test]
fn what_the_door_admits_the_execution_client_can_write() {
    for r in parse_instruments(&payload()) {
        if r.contract_type.as_deref() == Some("CURRENCY")
            && grid_refusal(&r.raw_symbol, r.contract_type.as_deref(), &r.properties).is_none()
        {
            let g = InstrumentGrid::from_properties(&r.properties)
                .unwrap_or_else(|e| panic!("{}: {e}", r.raw_symbol));
            assert_eq!(g.unit_decimals(), 0, "{}", r.raw_symbol);
            assert_eq!(
                power_of_ten(-(g.price_decimals() as i32)),
                Some(r.properties.tick_size),
                "{}",
                r.raw_symbol
            );
        }
    }
}

// --- the lent grid ------------------------------------------------------------------------------

/// **An order is written in its LENT cell's decimals, followed, and nothing else** (decision 0337 item 4, the owner's
/// ONE grid source): a finer grid the gatewayhub stored is the next order's; a symbol with no cell is refused by the
/// run loop with the shared refusal (`execution_grid_tests.rs`); nothing here can read the venue.
#[test]
fn an_orders_decimals_are_its_lent_cells_followed_and_a_grid_oanda_cannot_write_is_refused() {
    use vike_bridge_core::grid_cell::{GridBookLent, GridCell, GridLender};
    let grid =
        |tick: f64| SymbolProperties { tick_size: tick, step_size: 1.0, ..Default::default() };
    let cell = GridCell::new(grid(0.001));
    let lent = cell.clone();
    let mut book = GridBookLent::new(Some(GridLender::new(move |_| Ok(lent.clone()))));
    let decimals = |g: InstrumentGrid| (g.price_decimals(), g.unit_decimals());
    let written = |book: &mut GridBookLent| {
        lent_grid(&book.grid_of("USDJPY".into()).expect("lent"), "USD_JPY")
    };

    assert_eq!(written(&mut book).map(decimals), Ok((3, 0)), "the cell's grid");
    cell.store(grid(0.0001));
    assert_eq!(written(&mut book).map(decimals), Ok((4, 0)), "the venue's finer grid, at once");
    cell.store(grid(0.3));
    assert_eq!(
        written(&mut book),
        Err(RefusalOandaOrder::GridRow {
            instrument: "USD_JPY".into(),
            why: RefusalOandaGrid::PriceOff { tick: 0.3 }
        }),
        "a lent grid OANDA's decimals cannot write is refused in this bridge's words"
    );
}
