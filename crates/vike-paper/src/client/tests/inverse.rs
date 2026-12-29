//! A coin-margined (INVERSE) contract on the paper book. Its commission is the venue's rate on the order's
//! DOLLARS, stated in `USD`. A contract whose dollar value per unit only the venue's instrument row
//! states is refused in words. A linear symbol keeps the commission and the empty currency it always had.

use super::support::{bar, drain};
use super::*;
use vike_execution::ExecutionClient;
use vike_model::OrderRequest;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent};
use vike_order_sessions::test_support::{key, table};

/// Deribit's published taker rate in the worked example of a live `BTC-PERPETUAL` fill: 3.5 bps.
const TAKER: CommissionSchedule =
    CommissionSchedule::PercentMakerTaker { maker_bps: 0.0, taker_bps: 3.5 };

fn market(venue: Venue, symbol: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key("m1"),
        venue,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    }
}

/// Every event one market buy of `qty` on `symbol` produces, filled at the next open `open` with no
/// slippage under [`TAKER`].
fn one_buy(venue: Venue, symbol: &str, qty: f64, open: f64) -> (ExecutionClientPaper, Vec<Event>) {
    let mut c = ExecutionClientPaper::with_commission_schedule(venue, symbol, 0.0, TAKER);
    c.submit(&market(venue, symbol, qty), &table()).unwrap();
    c.on_bar(&bar(1, open, open, open, open));
    let events = drain(&mut c);
    (c, events)
}

fn the_fill(events: &[Event]) -> &FillEvent {
    events
        .iter()
        .find_map(|e| if let Event::Fill(f) = e { Some(f) } else { None })
        .expect("the market buy filled")
}

/// **An inverse fill pays the rate on its DOLLARS, at any price, and says `USD`.** Deribit's
/// `BTCUSD.P` (the venue's `BTC-PERPETUAL`) amount is dollars (bybit's `BTCUSD.P` contract is one dollar): a buy of 1,000 at
/// 60,000 owes the venue `0.00035 · 1,000 / 60,000 = 0.0000058333` BTC, which the engine values at
/// the fill price, 0.35. The book booked `1,000 · 60,000 · 0.00035 = 21,000` while it read every
/// symbol as linear, and stated no currency, which the engine would multiply by the price again
/// (`vike_execution::Account::commission_in_quote`).
#[test]
fn an_inverse_fill_pays_the_rate_on_its_dollars_and_says_usd() {
    for (venue, symbol) in [(Venue::Deribit, "BTCUSD.P"), (Venue::Bybit, "BTCUSD.P")] {
        for open in [60_000.0, 66_000.0] {
            let (c, events) = one_buy(venue, symbol, 1_000.0, open);
            let fill = the_fill(&events);
            assert_eq!(fill.last_qty, 1_000.0, "{symbol}: the quantity is the dollars, as given");
            assert_eq!(fill.last_price, open);
            assert_eq!(fill.commission, TAKER.commission(false, 1_000.0, 1.0), "{symbol} @ {open}");
            assert!(
                (fill.commission - 0.35).abs() < 1e-12,
                "{symbol} @ {open}: {}",
                fill.commission
            );
            assert_eq!(
                vike_model::asset_word(&fill.commission_asset),
                "USD",
                "{symbol}: the commission is dollars"
            );
            assert_eq!(
                c.fills.lock().unwrap()[0].commission,
                fill.commission,
                "the captured fill agrees"
            );
        }
    }
}

/// **A linear symbol keeps its commission and its empty currency**, the coin-settled venues' linear books
/// included: deribit's USDC perpetual is sized in coin, `0.01 · 60,000 · 0.00035`. An ibkr stock (its KEPT row's
/// class, decision 0290) and an fxcm currency pair, whose name fixes one unit, are linear 1.0 too.
#[test]
fn a_linear_fill_keeps_its_commission_and_its_empty_currency() {
    super::support::hold_ibkr_rows();
    for (venue, symbol, qty) in [
        (Venue::Deribit, "BTCUSDC.P", 0.01),
        (Venue::Bybit, "BTCUSDT", 0.01),
        (Venue::Binance, "BTCUSDT", 0.01),
        (Venue::Ibkr, "AAPL", 1.0),
        (Venue::Fxcm, "EURUSD", 1_000.0),
    ] {
        let (_, events) = one_buy(venue, symbol, qty, 60_000.0);
        let fill = the_fill(&events);
        assert_eq!(fill.commission.to_bits(), TAKER.commission(false, qty, 60_000.0).to_bits());
        assert_eq!(
            vike_model::asset_word(&fill.commission_asset),
            "",
            "{symbol}: no currency, as always"
        );
    }
}

/// **A binance COIN-M or okx inverse contract books the face its KEPT row states** (here the recorded lists,
/// `vike_catalog::hold_recorded_kept_lists`, held equal to the venue's rows by each bridge's tests), found by its user
/// name (decision 0290): binance's and okx's `BTCUSD.P` are 100 dollars a contract, so a buy of 10 at 60,000 is 1,000
/// dollars and owes the rate on them, `0.00035 · 1,000` = 0.35, stated in `USD`.
#[test]
fn a_coin_m_or_okx_inverse_contract_books_the_face_its_row_states() {
    vike_catalog::hold_recorded_kept_lists();
    for (venue, symbol) in [(Venue::Binance, "BTCUSD.P"), (Venue::Okx, "BTCUSD.P")] {
        let value = paper_contract_value(venue, Symbol::new(symbol))
            .unwrap_or_else(|why| panic!("{symbol}: its kept row states its face: {why}"));
        assert_eq!(value, ContractValue::inverse(100.0), "{symbol}");
        assert_eq!(value.order_notional(10.0, 60_000.0), 1_000.0, "{symbol}: 1,000 dollars");
        let (c, events) = one_buy(venue, symbol, 10.0, 60_000.0);
        let fill = the_fill(&events);
        assert_eq!(fill.last_qty, 10.0, "{symbol}: contracts, as given");
        assert!((fill.commission - 0.35).abs() < 1e-12, "{symbol}: {}", fill.commission);
        assert_eq!(
            vike_model::asset_word(&fill.commission_asset),
            "USD",
            "{symbol}: the commission is dollars"
        );
        assert_eq!(c.fills.lock().unwrap().len(), 1, "{symbol}: it filled");
    }
}

/// **Every listed binance COIN-M and okx inverse contract is valued at its kept row's face** (the faces the deleted
/// face tables stated, pinned on them 2026-11-14), by its user name in any case (decision 0290).
#[test]
fn every_listed_coin_m_and_okx_inverse_contract_is_valued_at_its_face() {
    vike_catalog::hold_recorded_kept_lists();
    for (venue, symbol, face) in [
        (Venue::Binance, "BTCUSD.P", 100.0),
        (Venue::Binance, "btcusd.p", 100.0),
        (Venue::Binance, "ETHUSD.P", 10.0),
        (Venue::Binance, "BTCUSD_261225", 100.0),
        (Venue::Binance, "BTCUSD_270326", 100.0),
        (Venue::Okx, "BTCUSD.P", 100.0),
        (Venue::Okx, "BTCUSD_261030", 100.0),
    ] {
        assert_eq!(
            paper_contract_value(venue, Symbol::new(symbol)),
            Ok(ContractValue::inverse(face)),
            "{symbol}"
        );
    }
}

/// **An inverse contract no kept row states is refused in words, and never fills.** Binance
/// COIN-M (`contractSize`) and okx (`ctVal`) value a contract at 100 dollars on BTC and 10 on most other
/// coins; a guessed unit books a wrong number by that factor. Neither name is in the recorded lists a test of
/// this binary may hold.
#[test]
fn an_inverse_contract_whose_unit_only_its_row_states_is_refused() {
    for (venue, symbol) in [(Venue::Binance, "SOLUSD.P"), (Venue::Okx, "ETHUSD.P")] {
        let (c, events) = one_buy(venue, symbol, 1.0, 60_000.0);
        let reason = events
            .iter()
            .find_map(|e| if let Event::OrderRejected(r) = e { Some(shown(r)) } else { None })
            .unwrap_or_else(|| panic!("{venue} {symbol} is refused: {events:?}"));
        assert!(reason.starts_with("paper-inverse-unit"), "{reason}");
        assert!(reason.contains(symbol), "{reason}");
        assert!(reason.contains(&format!("<project>/instruments/{venue}.json")), "{reason}");
        assert!(c.fills.lock().unwrap().is_empty(), "{symbol}: nothing rests, nothing fills");
    }
}

/// The reason a market buy of one unit of `symbol` on `venue` was refused, after checking nothing filled.
fn refusal_of(venue: Venue, symbol: &str) -> String {
    let (c, events) = one_buy(venue, symbol, 1.0, 60_000.0);
    assert!(c.fills.lock().unwrap().is_empty(), "{venue} {symbol}: nothing rests, nothing fills");
    events
        .iter()
        .find_map(|e| if let Event::OrderRejected(r) = e { Some(shown(r)) } else { None })
        .unwrap_or_else(|| panic!("{venue} {symbol} is refused: {events:?}"))
}

/// A refusal's words as a screen shows them: its `error` rendered.
fn shown(r: &vike_model::events::OrderRejected) -> String {
    vike_execution::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "")
}

/// **A deribit coin-settled option is refused, never booked at one dollar a unit**: its premium is coin, and
/// the live mount refuses it in the same words (`vike_deribit::catalog::coin_option_refusal`). A USDC option
/// is linear 1.0 and is not refused.
#[test]
fn a_deribit_coin_settled_option_is_refused_in_the_mounts_words() {
    for (symbol, coin) in [("BTC-5OCT26-74000-C", "BTC"), ("ETH-5OCT26-2300-P", "ETH")] {
        let reason = refusal_of(Venue::Deribit, symbol);
        assert!(reason.starts_with("paper-coin-option"), "{reason}");
        assert!(
            reason.contains(&format!(
                "{symbol} is a coin-settled option: its premium is quoted in {coin}"
            )),
            "{reason}"
        );
    }
    assert_eq!(
        paper_contract_value(Venue::Deribit, Symbol::new("SOL_USDC-12OCT26-96-P")),
        Ok(ContractValue::default())
    );
}

/// **A symbol whose unit only its row states is refused, never booked at 1**: an ibkr future (its currency its kept
/// row's, decision 0290's O-10), an fxcm CFD, every ig instrument (in the owner's words of 2026-11-16 until ig's demo
/// login states its size). A venue outside the roster (a test's book) keeps the default. A name that also states no
/// currency (`ES`, `US30`, an ibkr option's old spelling: an option has no user name off deribit, O-3) is refused for
/// its unknown currency first (flags IG-1, IBKR-1), its unit still refused.
#[test]
fn a_contract_whose_unit_only_its_row_states_is_refused() {
    const IBKR_OPTION: &str = "SPY.SMART.USD.OPT.20261218.500.C";
    super::support::hold_ibkr_rows();
    for (venue, symbol, words) in [
        (Venue::Ibkr, "ES_261218", "paper-contract-unit"),
        (Venue::Ibkr, IBKR_OPTION, "paper-contract-unit"),
        (Venue::Ibkr, "ES", "paper-contract-unit"),
        (Venue::Fxcm, "XAUUSD", "paper-contract-unit"),
        (Venue::Fxcm, "US30", "paper-contract-unit"),
        (Venue::Ig, "EURUSD", "no price: no demo login for ig"),
    ] {
        let unit = paper_contract_value(venue, Symbol::new(symbol)).expect_err(symbol).to_string();
        assert!(unit.starts_with(words), "{venue} {symbol}: {unit}");
        let first = if matches!(symbol, "ES" | "US30" | IBKR_OPTION) {
            "paper-quote-currency"
        } else {
            words
        };
        let reason = refusal_of(venue, symbol);
        assert!(reason.starts_with(first), "{venue} {symbol}: {reason}");
        assert!(reason.contains(symbol), "{reason}");
    }
    assert_eq!(paper_contract_value(Venue::Sim, Symbol::new("ES")), Ok(ContractValue::default()));
}

/// **Every refusal that names its venue, byte for byte**: the venue is printed as its word in each. The other
/// tests pin these by their first words only.
#[test]
fn the_refusals_that_name_the_venue_are_pinned_byte_for_byte() {
    assert_eq!(
        paper_contract_value(Venue::Binance, Symbol::new("SOLUSD.P")).map_err(|r| r.to_string()),
        Err("paper-inverse-unit: SOLUSD.P is a coin-margined contract on binance, and only the venue's \
             instrument row states what one contract is worth (100 dollars on BTC, 10 on most other coins). \
             No kept instrument list on this box carries its row (the datahub's \
             <project>/instruments/binance.json), so a paper book would book a guessed unit. Refresh \
             binance's instrument list, or paper a linear symbol of this venue"
            .to_string())
    );
    assert_eq!(
        paper_contract_value(Venue::Fxcm, Symbol::new("XAUUSD")).map_err(|r| r.to_string()),
        Err("paper-contract-unit: XAUUSD on fxcm is a contract whose unit only the venue's instrument row \
             states (a future's or an option's multiplier, an epic's contract size, a CFD's multiplier), and \
             a paper book holds no row, so it would book 1 where the venue books the row's figure. Paper a \
             symbol whose unit is one: on ibkr a stock, an ETF, a pair or a coin by its user name (AAPL, \
             USDJPY) over the operator's kept ibkr row of it (`vike-trader data instruments add --venue ibkr`), \
             on fxcm a currency pair (EURUSD); ig has none"
            .to_string())
    );
    assert_eq!(
        foreign_quote_refusal(Venue::Ig, Symbol::new("IX.D.DAX.IFD.IP"))
            .map(|r| r.to_string())
            .as_deref(),
        Some(
            "paper-quote-currency: the currency IX.D.DAX.IFD.IP is quoted in is not known (no kept \
             instrument row of it on this box states one, and its name names none), and a paper book is \
             one USD ledger, so it would book an unknown currency as USD. Refresh ig's instrument list, or \
             use a demo account, where the venue states the currency"
        )
    );
    let deribit = CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 0.125 };
    assert_eq!(
        unpriced_option_refusal(
            Venue::Deribit,
            Symbol::new("BTC_USDC-25JUL26-60000-C"),
            Some(deribit)
        )
        .map(|r| r.to_string())
        .as_deref(),
        Some(
            "paper-option-fee: BTC_USDC-25JUL26-60000-C is an option, and deribit charges its commission on the \
             UNDERLYING (BTCUSDC.P or BTCUSDC); this paper book has no price for it, so it would charge the \
             premium instead, about the underlying-to-premium ratio too little. Trade it on a demo account, \
             where the venue charges its own commission"
        )
    );
}
