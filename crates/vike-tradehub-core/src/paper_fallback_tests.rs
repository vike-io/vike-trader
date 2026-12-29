//! The paper book's HALT arming and its slippage, asserted on the CONSTRUCTED book.

use super::{holds_credentials, report_not_running, report_table_decision};
use crate::AdapterPolicy;
use vike_model::Venue;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

/// Every paper book `make_engine` builds — a `paper`-tier account's simulator, the one place a
/// paper engine is still built (decision 0156) — arms the operator HALT sentinel.
///
/// A paper book is a MOUNT, so `touch <project>/settings/state/HALT` must reach it. Before
/// `paper_client`, eleven paper arms armed nothing: an all-paper daemon silently observed no HALT
/// file.
///
/// ⚠ Asserts on the CONSTRUCTED book, not the source text: a text gate cannot tell an armed
/// construction from an unarmed one. Drop `.with_halt_path(..)` from `paper_client` -> red.
#[test]
fn the_paper_fallback_every_venue_arm_uses_is_halt_armed() {
    let client =
        super::paper_client(Venue::Binance, "BTCUSDT", 0.0, vike_model::CommissionSchedule::Free);
    assert!(
        client.halt_path().is_some(),
        "a paper-tier account's book must arm the HALT sentinel — an operator rehearses the \
         kill switch on exactly this mount"
    );
}

/// A market buy of 1 on `book`: the bar before it (price 100, volume 10), then the bar it fills on (price 100, volume
/// `volume`). Every fill the book made.
fn market_buy_fills(
    mut book: vike_paper::ExecutionClientPaper,
    volume: f64,
) -> Vec<vike_model::Fill> {
    use vike_execution::ExecutionClient as _;
    let bar = |timestamp, volume| vike_marketdata::Bar {
        timestamp,
        open: 100.0,
        high: 100.0,
        low: 100.0,
        close: 100.0,
        volume,
        symbol: None,
    };
    book.on_bar(&bar(0, 10.0));
    book.submit(
        &vike_model::OrderRequest {
            order_client_id: key("m"),
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        },
        &vike_order_sessions::test_support::table(),
    )
    .unwrap();
    book.on_bar(&bar(60_000, volume));
    book.fills.lock().unwrap().clone()
}

/// The terms of a node whose default binance account's strategies state `costs`.
fn costs_on_binance(costs: vike_model::Costs) -> crate::PaperBookTerms {
    let account = AccountRef { venue: Venue::Binance, label: AccountLabel::Default };
    crate::PaperBookTerms { costs: [(account, costs)].into(), ..crate::PaperBookTerms::default() }
}

/// **A paper book's commission is what its account's strategies state, else its venue's table by the symbol's KEPT
/// row, else none** (the owner's law of 2026-12-25, `super::paper_commission_of`). A held row is charged its class's
/// table row (binance's pair and its perpetual are priced apart by the ROW); a symbol with no kept row is charged
/// NOTHING, whatever its name says, and that is said once at `warn`, naming the venue, the symbol and the refresh; a
/// stated commission wins over the row and needs none, and says nothing.
#[tracing_test::traced_test]
#[test]
fn a_paper_books_commission_is_the_stated_one_else_its_kept_rows_else_none() {
    use vike_venues::commission_schedule_for;
    crate::test_kept_rows::hold();
    let missing = "has no row in the datahub's kept instrument list";
    fn of(
        venue: Venue,
        symbol: &str,
        terms: Option<&crate::PaperBookTerms>,
    ) -> vike_model::CommissionSchedule {
        super::paper_commission_of(venue, symbol, &AccountLabel::Default, terms)
    }
    assert_eq!(of(Venue::Binance, "BTCUSDT", None), commission_schedule_for("binance"));
    assert_eq!(of(Venue::Binance, "BTCUSDT.P", None), commission_schedule_for("binance-perp"));
    assert_eq!(of(Venue::Bybit, "ETHUSDT", None), commission_schedule_for("bybit-spot"));
    assert!(!logs_contain(missing), "a held row says nothing");

    // A stated commission is the book's, with or without a row, and no row is asked for.
    let mut params = vike_model::params::Params::new();
    vike_model::set_axis(
        &mut params,
        "commission.percent",
        vike_model::params::ParamValue::Float(0.1),
    );
    let costs = vike_fills::costs::costs_of(&params, None, None).expect("the grammar reads it");
    let stated = costs.commission.schedule().expect("a counted commission has a schedule");
    let bybit = AccountRef { venue: Venue::Bybit, label: AccountLabel::Default };
    let terms = crate::PaperBookTerms {
        costs: [(bybit, costs)].into(),
        ..crate::PaperBookTerms::default()
    };
    assert_eq!(of(Venue::Bybit, "ETHUSDT", Some(&terms)), stated, "stated wins over the row");
    assert_eq!(of(Venue::Bybit, "ETHUSDT.P", Some(&terms)), stated, "stated needs no row");
    assert!(!logs_contain(missing), "a stated commission says nothing");

    // No kept row and nothing stated: none, never the perpetual schedule its name would have read as.
    assert_eq!(of(Venue::Bybit, "ETHUSDT.P", None), vike_model::CommissionSchedule::Free);
    assert!(logs_contain(
        "`bybit` `ETHUSDT.P` has no row in the datahub's kept instrument list, so the venue's commission \
         table is not applied: its fills are charged no commission unless the strategy states one. \
         `vike-trader data catalog refresh` writes the list"
    ));
    logs_assert(|lines: &[&str]| match lines.iter().filter(|l| l.contains(missing)).count() {
        1 => Ok(()),
        n => Err(format!("the missing row is said once, got {n}")),
    });
    // A venue whose table is free loses nothing with the row: nothing is said of it.
    assert_eq!(of(Venue::Oanda, "EURGBP", None), vike_model::CommissionSchedule::Free);
    logs_assert(|lines: &[&str]| match lines.iter().filter(|l| l.contains(missing)).count() {
        1 => Ok(()),
        n => Err(format!("a free table is not a missing commission, got {n} lines")),
    });
}

/// **A paper book whose strategies state no cost charges its venue's commission table by its kept row and NO
/// slippage** (decision 0327: the old default of 2 basis points is gone, as in a backtest), with no policy at all and
/// with one that carries no terms, and it is HALT-armed: the same fill as a book built at the table's row with no
/// slippage.
#[test]
fn a_paper_book_whose_strategies_state_no_cost_charges_its_kept_row_and_no_slippage() {
    crate::test_kept_rows::hold();
    let row = vike_venues::commission_schedule_for("binance");
    let reference =
        market_buy_fills(super::paper_client(Venue::Binance, "BTCUSDT", 0.0, row), 10.0);
    assert!(reference[0].commission > 0.0, "premise: binance's pair is charged");
    for terms in [None, Some(&crate::PaperBookTerms::default())] {
        let lane =
            super::paper_commission_of(Venue::Binance, "BTCUSDT", &AccountLabel::Default, terms);
        let book =
            super::paper_book_for(Venue::Binance, "BTCUSDT", &AccountLabel::Default, terms, lane);
        assert_eq!(book.slippage, 0.0, "no stated slippage is none");
        assert!(book.halt_path().is_some(), "the book is HALT-armed");
        let fills = market_buy_fills(book, 10.0);
        assert_eq!(fills.len(), 1);
        assert_eq!(
            (fills[0].price.to_bits(), fills[0].commission.to_bits()),
            (reference[0].price.to_bits(), reference[0].commission.to_bits()),
            "the kept row's commission, at the open"
        );
    }
}

/// **The costs the account's strategies state price its paper book** (decision 0327, the backtest's grammar): their
/// commission is the commission instead of the venue's table, their slippage moves the fill, and an account they do not
/// state costs for keeps its kept row's schedule.
#[test]
fn the_strategies_costs_price_the_paper_book() {
    crate::test_kept_rows::hold();
    let commission = |account: &AccountLabel, terms: &crate::PaperBookTerms| {
        super::paper_commission_of(Venue::Binance, "BTCUSDT", account, Some(terms))
    };
    let mut params = vike_model::params::Params::new();
    let percent = vike_model::params::ParamValue::Float;
    vike_model::set_axis(&mut params, "commission.percent", percent(0.1));
    vike_model::set_axis(&mut params, "slippage.percent", percent(0.05));
    let costs = vike_fills::costs::costs_of(&params, None, None).expect("the grammar reads them");
    let terms = costs_on_binance(costs.clone());
    let book = super::paper_book_for(
        Venue::Binance,
        "BTCUSDT",
        &AccountLabel::Default,
        Some(&terms),
        commission(&AccountLabel::Default, &terms),
    );
    assert_eq!(book.slippage, 0.0005, "0.05% of the price");
    let fills = market_buy_fills(book, 10.0);
    let reference = market_buy_fills(
        super::paper_client(
            Venue::Binance,
            "BTCUSDT",
            0.0005,
            costs.commission.schedule().expect("a counted commission has a schedule"),
        ),
        10.0,
    );
    assert_eq!(
        (fills[0].price.to_bits(), fills[0].commission.to_bits()),
        (reference[0].price.to_bits(), reference[0].commission.to_bits()),
        "the strategy's commission and slippage, as a book built with them"
    );
    assert!(fills[0].price > 100.0, "a buy pays the slippage");
    // Another account's book keeps its kept row's schedule and no slippage.
    let other = AccountLabel::parse("OTHER").expect("a label");
    let row = commission(&other, &terms);
    assert_eq!(row, vike_venues::commission_schedule_for("binance"), "the costs are the account's");
    let book = super::paper_book_for(Venue::Binance, "BTCUSDT", &other, Some(&terms), row);
    assert_eq!(book.slippage, 0.0, "the costs are the account's");
}

/// **The run part's `exchange.volume_limit` caps the book by the backtest's volume law** (decision 0327): a market buy
/// of 1 meeting a bar that traded 0.5 fills 0.25 under a cap of 0.5, and whole with no cap, the book it always built.
#[test]
fn the_run_parts_volume_limit_caps_the_paper_book() {
    let sizes = |terms: &crate::PaperBookTerms| {
        let free = vike_model::CommissionSchedule::Free;
        let book = super::paper_book_for(
            Venue::Binance,
            "BTCUSDT",
            &AccountLabel::Default,
            Some(terms),
            free,
        );
        market_buy_fills(book, 0.5).iter().map(|f| f.size).collect::<Vec<_>>()
    };
    assert_eq!(sizes(&crate::PaperBookTerms::default()), [1.0], "no cap: the fill is whole");
    let capped = crate::PaperBookTerms {
        exchange: vike_model::ProfileExchange { volume_limit: Some(0.5), ..Default::default() },
        ..crate::PaperBookTerms::default()
    };
    assert_eq!(sizes(&capped), [0.25], "the cap's share of the bar's traded volume");
}

/// **A `paper` account's engine gives each of its books the run part's options and its files' maker law** (decision
/// 0327): the book walk the run part states, the maker law its strategy files declare for THIS account, and nothing
/// for an account whose files declare none.
#[test]
fn a_paper_accounts_books_take_the_run_parts_options_and_their_files_maker_law() {
    let account = AccountRef { venue: Venue::Binance, label: AccountLabel::Default };
    let terms = crate::PaperBookTerms {
        exchange: vike_model::ProfileExchange {
            fill_model: Some("l2book".to_string()),
            ..Default::default()
        },
        quotes_maker: [account].into(),
        ..crate::PaperBookTerms::default()
    };
    let free = vike_model::CommissionSchedule::Free;
    let book = |label: AccountLabel| {
        super::paper_book_for(Venue::Binance, "BTCUSDT", &label, Some(&terms), free).armed_terms()
    };
    assert_eq!(book(AccountLabel::Default), ["book_walk", "maker_law"]);
    let other = AccountLabel::parse("OTHER").expect("a label");
    assert_eq!(book(other), ["book_walk"], "the files' word is the account's");
}

/// **A paper start says, at `error`, that its book will refuse a symbol quoted in another fiat
/// currency** (the book has no rate source, `vike_paper::foreign_quote_refusal`), for the engine symbol
/// and for each declared leg; a dollar-quoted leg is not named.
#[tracing_test::traced_test]
#[test]
fn a_paper_start_on_a_foreign_quoted_symbol_says_so() {
    use vike_model::accounts::account_keys::AccountLabel;
    let legs = ["EURGBP".to_string(), "EURUSD".to_string()];
    let _ = super::paper_engine(Venue::Oanda, "USDJPY", &AccountLabel::Default, &legs, None, None);
    assert!(logs_contain("USDJPY is quoted in JPY"));
    assert!(logs_contain("EURGBP is quoted in GBP"));
    assert!(!logs_contain("EURUSD is quoted"), "a dollar-quoted leg is not refused");
}

/// **A paper start on a deribit USDC option says, at `error`, that its book will refuse it**: the book has
/// no price for the option's underlying, and deribit charges an option a share of the underlying (a measured
/// fill paid 0.2318 where the premium reading charged 0.0057), so it is refused, never charged on the
/// premium (`vike_paper`'s commission tests hold the book's refusal). The engine's perpetual says nothing of it.
/// The option's schedule is its KEPT row's (held here): an option with no kept row is charged none, with the one
/// warning every such symbol gets, and nothing is refused.
#[tracing_test::traced_test]
#[test]
fn a_paper_start_on_a_deribit_usdc_option_says_its_book_refuses_it() {
    use vike_model::accounts::account_keys::AccountLabel;
    crate::test_kept_rows::hold();
    let option = "BTC_USDC-27NOV26-80000-C";
    let perp = "BTC_USDC-PERPETUAL";
    let _ = super::paper_engine(Venue::Deribit, perp, &AccountLabel::Default, &[], None, None);
    assert!(!logs_contain("paper-option-fee"), "a perpetual is no option");
    let _ = super::paper_engine(Venue::Deribit, option, &AccountLabel::Default, &[], None, None);
    assert!(logs_contain(&format!("paper-option-fee: {option} is an option")));
    let unlisted = "BTC_USDC-25DEC26-90000-C";
    let _ = super::paper_engine(Venue::Deribit, unlisted, &AccountLabel::Default, &[], None, None);
    assert!(!logs_contain(&format!("paper-option-fee: {unlisted}")), "no kept row: no commission");
}

/// The other half: a start on a dollar-quoted or unnamed-quote symbol logs nothing of the kind.
#[tracing_test::traced_test]
#[test]
fn a_paper_start_on_a_dollar_quoted_symbol_says_nothing() {
    use vike_model::accounts::account_keys::AccountLabel;
    for (venue, symbol) in
        [(Venue::Oanda, "EURUSD"), (Venue::Binance, "BTCUSDT"), (Venue::Alpaca, "AAPL")]
    {
        let _ = super::paper_engine(venue, symbol, &AccountLabel::Default, &[], None, None);
    }
    assert!(!logs_contain("paper-quote-currency"));
}

/// **A paper start on an ig epic says no refusal**: its unit is stated by the node over ig's demo login AFTER the
/// engine exists (`vike_venues::venue_paper_unit::unit_stated_over_demo_login`), so nothing can have stated it yet and the start said
/// `no price: no demo login for ig` at `error` on every boot of the CI box (2026-11-19) with the demo login up. It says
/// at `info` that the size waits for the node; the stater says a missing demo login (`TradeLeaseRegistry::state_paper_units`).
#[tracing_test::traced_test]
#[test]
fn a_paper_start_on_an_ig_epic_waits_for_the_node_without_an_error() {
    use vike_model::accounts::account_keys::AccountLabel;
    let _ = super::paper_engine(Venue::Ig, "EURUSD", &AccountLabel::Default, &[], None, None);
    assert!(!logs_contain("no price: no demo login for ig"));
    assert!(logs_contain("until the node states its unit"));
}

/// **A paper engine books a coin-margined contract by the law live books it by** (decisions 0170 and 0258).
/// Deribit's `BTC-PERPETUAL` amount is dollars: an order of 10 at 65,700 is worth 10, and it was worth
/// 657,000 while the paper grid read every symbol as linear. The round trip is the worked example of a
/// live Deribit fill: buy 1,000 at 60,000 and sell 1,000 at 66,000, taker 3.5 bps. The engine is mounted on
/// an inverse contract, so it keeps its books in BTC like a live one: realized `1,000 · (1/60,000 −
/// 1/66,000)` = 0.0015151515 BTC (100 dollars at the exit), the 0.35-dollar commission of each leg at its price
/// (0.0000058333 + 0.0000053030 BTC), 0.0015040152 BTC net, which is the venue's 99.265 dollars at 66,000.
/// Linear, the same fills booked 6,000,000 and 21,000 + 23,100 of commissions.
///
/// The same dollars on a binance COIN-M or okx inverse contract are 10 contracts of the 100-dollar face
/// their KEPT row states (here the recorded lists, held equal to the venue's rows by each bridge's tests), so 10
/// at 60,000 is 1,000 dollars of notional and the books are the same to the bit's tolerance.
#[test]
fn a_paper_engine_books_an_inverse_perpetual_by_the_live_law() {
    // The recorded binance and okx lists, and deribit's kept row of its coin-margined perpetual: a paper book reads
    // the row its user name finds (decision 0290). This crate's one kept-row world.
    crate::test_kept_rows::hold();
    for (venue, symbol, face, qty) in [
        (Venue::Deribit, "BTCUSD.P", 1.0, 1_000.0),
        (Venue::Binance, "BTCUSD.P", 100.0, 10.0),
        (Venue::Okx, "BTCUSD.P", 100.0, 10.0),
    ] {
        a_round_trip_books_the_live_law(venue, symbol, face, qty);
    }
}

/// [`a_paper_engine_books_an_inverse_perpetual_by_the_live_law`] on one contract whose face is `face`
/// dollars: `qty` contracts are 1,000 dollars.
fn a_round_trip_books_the_live_law(venue: Venue, symbol: &str, face: f64, qty: f64) {
    use vike_execution::ExecutionClient;
    use vike_model::accounts::account_keys::AccountLabel;
    let (mut engine, _) =
        super::paper_engine(venue, symbol, &AccountLabel::Default, &[], None, None);
    let value = engine.account.contract_value_of_key(symbol.into());
    assert_eq!(value, vike_model::ContractValue::inverse(face), "{symbol}");
    assert_eq!(value.order_notional(qty, 60_000.0), 1_000.0, "{symbol}: 1,000 dollars");
    assert_eq!(value.order_notional(10.0, 65_700.0), 10.0 * face, "{symbol}: not 657,000");

    let taker =
        vike_model::CommissionSchedule::PercentMakerTaker { maker_bps: 0.0, taker_bps: 3.5 };
    let mut book = super::paper_client(venue, symbol, 0.0, taker);
    for (order_client_id, side, open) in [("buy", 1, 60_000.0), ("sell", -1, 66_000.0)] {
        book.submit(
            &vike_model::OrderRequest {
                order_client_id: key(order_client_id),
                venue,
                symbol: symbol.into(),
                side,
                qty,
                order_type: vike_model::OrderType::Market,
                ..Default::default()
            },
            &vike_order_sessions::test_support::table(),
        )
        .unwrap();
        book.on_bar(&vike_marketdata::Bar {
            timestamp: 1,
            open,
            high: open,
            low: open,
            close: open,
            volume: 0.0,
            symbol: None,
        });
        while let Some(event) = book.poll_events() {
            if let vike_model::events::Event::Fill(fill) = event {
                let folds = vike_order_sessions::test_support::in_table(|| {
                    engine.account.apply_fill(&fill)
                });
                assert!(folds.applied(), "{order_client_id} folds");
            }
        }
    }
    let account = &engine.account;
    assert!(account.coin_key().is_some(), "a coin ledger");
    let coin_pnl = 1_000.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    assert!((account.realized_pnl - coin_pnl).abs() < 1e-15, "realized {}", account.realized_pnl);
    let commissions = 0.35 / 60_000.0 + 0.35 / 66_000.0;
    assert!(
        (account.commissions_paid - commissions).abs() < 1e-15,
        "commissions {}",
        account.commissions_paid
    );
    let net = account.realized_pnl - account.commissions_paid;
    assert!((net * 66_000.0 - 99.265).abs() < 1e-9, "net {net} BTC");
}

/// **A paper spot pair books `Cash`, as its live twin does** (the spot rule, owner 2026-11-11): a paper account
/// must not be the permissive side of live, and a `Cross` spot pair let a paper strategy sell coins it never
/// bought (go short on spot), which the live engine refuses (`cash_oversell_denial`). A derivative keeps `Cross`.
#[test]
fn a_paper_spot_pair_books_cash_like_its_live_twin() {
    use vike_model::MarginMode;
    use vike_model::accounts::account_keys::AccountLabel;
    for (venue, symbol, mode) in [
        (Venue::Binance, "BTCUSDT", MarginMode::Cash),
        (Venue::Bybit, "DOGEUSDT", MarginMode::Cash),
        (Venue::Okx, "BTCUSDT", MarginMode::Cash),
        (Venue::Binance, "BTCUSDT.P", MarginMode::Cross),
        (Venue::Bybit, "BTCUSDT.P", MarginMode::Cross),
    ] {
        let (engine, _) =
            super::paper_engine(venue, symbol, &AccountLabel::Default, &[], None, None);
        assert_eq!(engine.account.default_margin_mode_of(symbol), mode, "{venue} {symbol}");
    }
}

/// **A linear paper engine keeps the empty grid it always had**: the coin-settled venues' linear books
/// included, so its journal snapshot and every number it books are what they were.
#[test]
fn a_linear_paper_engine_keeps_an_empty_grid() {
    use vike_model::accounts::account_keys::AccountLabel;
    for (venue, symbol) in [
        (Venue::Deribit, "BTC_USDC-PERPETUAL"),
        (Venue::Bybit, "BTCUSDT"),
        (Venue::Binance, "BTCUSDT.P"),
    ] {
        let (engine, _) =
            super::paper_engine(venue, symbol, &AccountLabel::Default, &[], None, None);
        assert!(engine.account.contract_value_grid().is_empty(), "{venue} {symbol}");
    }
}

/// **A paper start on a coin-margined contract whose unit only its row states, and no kept row of it is
/// read, says, at `error`, that its book refuses it** (binance COIN-M, by its user name: decision 0290), as it says
/// a foreign-quoted symbol. One a kept row states is valued, not refused. (okx's inverse user name `ETHUSD.P` is no
/// longer read as inverse with no row: the catalog's name rule reads okx's own ids, the open item in
/// `C:/Projects/worktrees/DEFERRED.md`'s SYM-NAMES door row.)
#[tracing_test::traced_test]
#[test]
fn a_paper_start_on_an_inverse_contract_it_cannot_value_says_so() {
    use vike_model::accounts::account_keys::AccountLabel;
    crate::test_kept_rows::hold();
    let _ = super::paper_engine(
        Venue::Binance,
        "SOLUSD_261225",
        &AccountLabel::Default,
        &[],
        None,
        None,
    );
    let legs = ["ETHUSD_270326".to_string(), "BTCUSD_261225".to_string()];
    let _ =
        super::paper_engine(Venue::Binance, "BTCUSDT.P", &AccountLabel::Default, &legs, None, None);
    assert!(logs_contain("paper-inverse-unit: SOLUSD_261225"));
    assert!(logs_contain("paper-inverse-unit: ETHUSD_270326"));
    assert!(!logs_contain("paper-inverse-unit: BTCUSD_261225"), "its kept row states it");
    assert!(!logs_contain("paper-inverse-unit: BTCUSDT.P"), "a linear perpetual is not refused");
}

/// A directory of one `oanda` demo account row `id` 1 (`active` as asked), the key NAMES it owns and
/// an EMPTY credential book: the shape of the tradehub's directory, which holds no venue VALUE
/// (decision 0146's second reopener).
fn names_only_directory(active: bool, names: &[&str]) -> AdapterPolicy {
    let row = vike_secrets::AccountRow {
        id: 1,
        venue: "oanda".to_string(),
        tier: vike_model::AccountTier::Demo,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol("oanda").map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    };
    let keys = (!names.is_empty()).then(|| {
        std::collections::BTreeMap::from([(
            1,
            vike_secrets::AccountKeys {
                prefixes: vec![],
                names: names.iter().map(|n| n.to_string()).collect(),
            },
        )])
    });
    AdapterPolicy {
        accounts: vike_secrets::account_directory::AccountDirectory::from_rows(
            vike_secrets::AccountRows::Known(vec![row]),
            keys,
        ),
        ..AdapterPolicy::default()
    }
}

/// **`holds_credentials` answers from the key NAMES when the directory holds no book**: the tradehub
/// reads no venue value, so its book is empty by design, and without the names the `ARMING:` line of
/// an account that does hold keys would drop from `warn` to `debug`. The book half still answers for
/// a process that holds values. Drop the `keys` arm from `holds_credentials` -> the first assertion
/// is red; drop the book arm -> the third is.
#[test]
fn an_account_holds_credentials_by_its_key_names_when_the_book_is_empty() {
    use vike_model::accounts::account_keys::AccountLabel;
    let label = AccountLabel::Default;
    let named = names_only_directory(false, &["oanda_demo_api_key"]);
    assert!(holds_credentials(Some(&named), "oanda", &label), "a key name is a held credential");
    assert!(!holds_credentials(Some(&named), "ig", &label), "another venue's rows are not it");
    assert!(
        !holds_credentials(Some(&names_only_directory(false, &[])), "oanda", &label),
        "an account that owns no key name holds nothing"
    );
    // The book half: a planted value with no key names (a process that holds values).
    let mut book = vike_secrets::account_credentials::CredentialRegistry::new();
    book.insert_account(1, "API_KEY", "v");
    let mut valued = names_only_directory(false, &[]);
    valued.accounts = valued.accounts.with_credentials(book);
    assert!(holds_credentials(Some(&valued), "oanda", &label));
    assert!(!holds_credentials(None, "oanda", &label), "no policy, no directory, no credentials");
}

/// The LEVEL of the `ARMING:` line follows it: `warn` ("It has credentials") for an inactive account
/// whose keys are named, `debug` ("no credentials either") for one that owns none — with the book
/// empty in both.
#[tracing_test::traced_test]
#[test]
fn the_arming_line_of_a_named_key_account_is_a_warn_with_an_empty_book() {
    use vike_model::accounts::account_keys::AccountLabel;
    let block = vike_model::ArmingBlock::AccountInactive;
    report_table_decision(
        "oanda",
        &AccountLabel::Default,
        block,
        Some(&names_only_directory(false, &["oanda_demo_api_key"])),
    );
    assert!(logs_contain("WARN"), "the line is a warn");
    assert!(logs_contain("It has credentials"));
    assert!(!logs_contain("no credentials either"));
}

/// The other half of the pair, in its own test so its capture holds only its own line.
#[tracing_test::traced_test]
#[test]
fn the_arming_line_of_a_keyless_account_stays_a_debug_with_an_empty_book() {
    use vike_model::accounts::account_keys::AccountLabel;
    report_table_decision(
        "oanda",
        &AccountLabel::Default,
        vike_model::ArmingBlock::AccountInactive,
        Some(&names_only_directory(false, &[])),
    );
    assert!(logs_contain("no credentials either"));
    assert!(!logs_contain("It has credentials"));
    assert!(!logs_contain("WARN"));
}

/// **Every cause only the network or the box could produce is an `error`**, the price path's included: the
/// `ARMING:` line of an account that does not run because the DATAHUB is away used to be a `warn` while the
/// `PRICE FEEDS UNAVAILABLE` line beside it was an `error`, and its two siblings (`gatewayhub unavailable`, `adapter
/// failed`) were `error`s. An ordinary refusal (no credentials) stays a `warn`.
#[tracing_test::traced_test]
#[test]
fn the_arming_line_of_every_network_or_box_cause_is_an_error() {
    use vike_model::ArmingBlock;
    use vike_model::accounts::account_keys::AccountLabel;
    let louder = [
        ArmingBlock::PreflightFailed,
        ArmingBlock::AdapterFailed,
        ArmingBlock::GatewayUnavailable,
        ArmingBlock::FeedsUnavailable,
    ];
    for block in louder.into_iter().chain([ArmingBlock::NoCredentials]) {
        report_not_running(
            &crate::ArmingNotRunning {
                venue: "binance".to_string(),
                account: AccountLabel::Default,
                tier: Some(vike_model::AccountTier::Demo),
                block,
            },
            None,
            None,
        );
    }
    logs_assert(|lines: &[&str]| {
        let level_of = |block: ArmingBlock| -> Result<&str, String> {
            let needle = format!("does NOT RUN — {}:", block.as_str());
            lines
                .iter()
                .find(|l| l.contains(&needle))
                .map(|l| if l.contains(" ERROR ") { "ERROR" } else { "other" })
                .ok_or_else(|| format!("no line for {}: {lines:?}", block.as_str()))
        };
        for block in louder {
            if level_of(block)? != "ERROR" {
                return Err(format!("{} is not logged at error", block.as_str()));
            }
        }
        if level_of(ArmingBlock::NoCredentials)? == "ERROR" {
            return Err("an ordinary refusal must stay a warn".to_string());
        }
        Ok(())
    });
}

/// **A new paper account row starts at the ONE paper balance, and a 1000 EUR market buy fills at the ask** (the owner's
/// ruling of 2026-11-16). the CI box's paper accounts were seeded 1000 by the box's only mount (`seed_cash = 1000.0`), so
/// at 1x a 1000 EUR buy (~1085 USD) was denied `insufficient-margin`; a paper engine now starts on
/// [`crate::PAPER_SEED_CASH`] whatever the mounts state, while a demo engine keeps the figure its venue's balance
/// replaces. The quote is the paper book's clock: the buy fills at the CURRENT ask.
#[test]
fn a_new_paper_account_row_starts_at_the_one_paper_balance_and_fills_at_the_ask() {
    use std::time::Duration;
    use vike_execution::Command;
    use vike_log::poll::wait_until;
    use vike_model::OrderIntent;

    let policy = AdapterPolicy::default();
    let build = || {
        super::paper_engine(
            Venue::Dukascopy,
            "EURUSD",
            &vike_model::accounts::account_keys::AccountLabel::parse("PAPER").expect("a label"),
            &[],
            None,
            Some(&policy),
        )
        .0
    };
    let mount_seed = 1_000.0;
    assert_eq!(crate::engine_seed(&build(), mount_seed), crate::PAPER_SEED_CASH);
    assert_eq!(crate::PAPER_SEED_CASH, 100_000.0);
    let mut demo = build();
    demo.set_tier(vike_model::AccountTier::Demo);
    assert_eq!(crate::engine_seed(&demo, mount_seed), mount_seed, "a demo engine is not paper");

    // What the order meets on each seed: the one paper balance fills it, the old mount seed denies it.
    let buy = |seed: f64| {
        let handle = vike_core::spawn_core(
            build(),
            vike_core::CoreConfig { seed_cash: seed, ..vike_core::CoreConfig::default() },
        );
        let sink = crate::CoreLaneSink::new(
            handle.bar_sender(),
            handle.market_sender(),
            handle.tick_sender(),
        );
        let quote = |ts: i64| {
            vike_data::DataClientSink::quote(
                &sink,
                vike_model::InstrumentKey::new(vike_model::Venue::Dukascopy, "EURUSD"),
                vike_marketdata::TickQuote {
                    timestamp: ts,
                    local_timestamp: 0,
                    bid: 1.08495,
                    ask: 1.08505,
                    bid_size: 1_000_000.0,
                    ask_size: 1_000_000.0,
                    symbol: "EURUSD".into(),
                },
            );
        };
        quote(1_000);
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(
            vike_model::OrderRequest {
                order_client_id: vike_order_sessions::OrderSessions::of_face(
                    handle.order_sessions(),
                )
                .parse("eur-1000"),
                venue: vike_model::Venue::Dukascopy,
                symbol: "EURUSD".into(),
                side: 1,
                qty: 1_000.0,
                order_type: vike_model::OrderType::Market,
                ..Default::default()
            },
        ))));
        let mut ts = 2_000;
        let settled = wait_until(Duration::from_secs(10), || {
            ts += 1_000;
            quote(ts);
            let snap = handle.snapshot();
            // a denial's ring line names the order alone (SPEC_NO_TEXT Q4): its typed twin says which
            let margin = Some(vike_model::RefusalOrderDenial::InsufficientMargin.error_code());
            snap.order("eur-1000").is_some_and(|o| o.filled_qty > 0.0)
                || snap.recent_notes.as_ref().is_some_and(|twins| {
                    twins.notes.iter().any(|n| {
                        matches!(&n.line, vike_execution::RecentLine::Order {
                            kind: vike_model::events::EventKind::OrderDenied,
                            error,
                            ..
                        } if error.as_deref().map(|kept| kept.code()) == margin)
                    })
                })
        });
        assert!(settled, "the order neither filled nor was denied");
        let snap = handle.snapshot();
        let filled = snap.order("eur-1000").map(|o| (o.filled_qty, o.average_fill_price));
        handle.shutdown_and_join();
        filled
    };
    let (qty, price) = buy(crate::PAPER_SEED_CASH).expect("filled on the one paper balance");
    assert_eq!(qty, 1_000.0);
    assert!((price - 1.08505).abs() < 1e-12, "the ask, on the one paper balance: {price}");
    assert_eq!(buy(mount_seed), None, "denied insufficient-margin on the old 1000 seed");
}

/// **A polymarket paper account mounted on no token fills a token's market buy at the ask** (decision 0285's
/// amendment of 2026-11-16: a manual paper order fills at the current quote on every venue): the account-wide
/// engine's client opens the token's book as the order comes, still HALT-armed, the token's quote fills it at the
/// ask, never the mid, and the account folds the fill.
#[test]
fn an_account_wide_polymarket_paper_engine_fills_a_tokens_market_buy_at_the_ask() {
    use vike_execution::ExecutionClient;
    use vike_model::accounts::account_keys::AccountLabel;
    const TOKEN: &str =
        "71321045679252212594626385532706912750332728571942532289631379312455583992563";
    let policy = AdapterPolicy::default();
    let (mut engine, _) = super::paper_engine(
        Venue::Polymarket,
        "",
        &AccountLabel::Default,
        &[],
        None,
        Some(&policy),
    );
    engine
        .client
        .submit(
            &vike_model::OrderRequest {
                order_client_id: key("buy"),
                venue: vike_model::Venue::Polymarket,
                symbol: TOKEN.into(),
                side: 1,
                qty: 100.0,
                order_type: vike_model::OrderType::Market,
                ..Default::default()
            },
            &vike_order_sessions::test_support::table(),
        )
        .unwrap();
    engine.client.on_tick_quote_key(vike_marketdata::Symbol::new(TOKEN), 0.48, 0.52, 1_000);
    let mut fills = Vec::new();
    while let Some(event) = engine.client.poll_events() {
        match event {
            vike_model::events::Event::Fill(fill) => fills.push(fill),
            vike_model::events::Event::OrderRejected(r) => panic!("rejected: {r:?}"),
            _ => {}
        }
    }
    assert_eq!(
        fills.iter().map(|f| (f.symbol.as_str(), f.last_qty, f.last_price)).collect::<Vec<_>>(),
        [(TOKEN, 100.0, 0.52)],
        "the ask, never the mid 0.50"
    );
    let folds =
        vike_order_sessions::test_support::in_table(|| engine.account.apply_fill(&fills[0]));
    assert!(folds.applied(), "the account folds it");
}

// ---- a paper account that states its money (decision 0243 item 5) ---------------------------------------

type EngineBoxed = vike_execution::Engine<
    Box<dyn vike_execution::ExecutionClient<Sessions = OrderSessions> + Send>,
>;

/// The engine clock of the tests below, in ms: a rate is observed at it and an order is judged at it.
const T0: i64 = 1_000_000;
const USDJPY: &str = "USDJPY";

/// Oanda's default `paper` account whose row states `symbol` and, when given, the `account_currency` fact.
fn paper_row_stating(symbol: &str, account_currency: Option<&str>) -> AdapterPolicy {
    paper_row_on(Venue::Oanda, symbol, account_currency)
}

/// [`paper_row_stating`] for `venue`'s default `paper` account.
fn paper_row_on(venue: Venue, symbol: &str, account_currency: Option<&str>) -> AdapterPolicy {
    AdapterPolicy::default().with_account_row(vike_secrets::AccountRow {
        id: 1,
        venue: venue.word().to_string(),
        tier: vike_model::AccountTier::Paper,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: Some(symbol.to_string()),
        margin_mode: None,
        facts: account_currency
            .map(|stated| ("account_currency".to_string(), stated.to_string()))
            .into_iter()
            .collect(),
    })
}

/// The paper engine of oanda's default account on `symbol` with `legs`, under `policy`, on the one paper balance.
fn oanda_paper(symbol: &str, legs: &[String], policy: Option<&AdapterPolicy>) -> EngineBoxed {
    paper_on(Venue::Oanda, symbol, legs, policy)
}

/// [`oanda_paper`] for `venue`'s default account.
fn paper_on(
    venue: Venue,
    symbol: &str,
    legs: &[String],
    policy: Option<&AdapterPolicy>,
) -> EngineBoxed {
    let (mut engine, _) =
        super::paper_engine(venue, symbol, &AccountLabel::Default, legs, None, policy);
    engine.equity_seed = crate::PAPER_SEED_CASH;
    engine.now_ms = T0;
    engine
}

/// The hash of everything `engine` journals.
fn hash_of(engine: &EngineBoxed) -> u64 {
    vike_order_sessions::test_support::in_table(|| {
        vike_execution::state_hash(&[engine.snapshot_state()])
    })
}

fn limit(
    id: &str,
    symbol: &str,
    side: i32,
    price: f64,
    reduce_only: bool,
) -> vike_model::OrderRequest {
    vike_model::OrderRequest {
        order_client_id: key(id),
        venue: Venue::Oanda,
        symbol: symbol.into(),
        side,
        qty: 1_000.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        reduce_only,
        ..Default::default()
    }
}

/// The denial `engine`'s gate answers `request` with at [`T0`], or `None` when it hands it to its book.
fn verdict(
    engine: &mut EngineBoxed,
    request: &vike_model::OrderRequest,
) -> Option<vike_model::RefusalOrderDenial> {
    let mut outbox = vike_execution::EventBusOutbox::default();
    engine.submit_order(request, T0, &mut outbox);
    outbox.0.iter().find_map(|event| match event {
        vike_model::events::Event::OrderDenied(denied) => {
            Some(denied.denial.expect("a denial of this build states its type"))
        }
        _ => None,
    })
}

/// Everything `engine`'s book says after a two-sided quote of `symbol`, folded into the engine as the core folds
/// it: the fills, and whether the book rejected an order.
fn book_answers(
    engine: &mut EngineBoxed,
    symbol: &str,
    (bid, ask): (f64, f64),
    ts: i64,
) -> (Vec<vike_model::events::FillEvent>, bool) {
    use vike_execution::ExecutionClient;
    use vike_model::events::Event;
    engine.client.on_tick_quote_key(vike_marketdata::Symbol::new(symbol), bid, ask, ts);
    let (mut fills, mut rejected) = (Vec::new(), false);
    let mut bus = vike_execution::EventBus::new();
    while let Some(event) = engine.client.poll_events() {
        match &event {
            Event::Fill(fill) => fills.push(fill.clone()),
            Event::OrderRejected(_) => rejected = true,
            _ => {}
        }
        vike_order_sessions::test_support::in_table(|| bus.publish(event, engine));
    }
    (fills, rejected)
}

/// **5b: a `paper` account whose row states no currency is the engine it was before the fact existed, byte for
/// byte.** [`NO_ROW_HASH`] is the hash `origin/main` took of this engine before decision 0243's paper phase 3
/// (2026-12-24); a row that states no fact, and one that states a currency a paper account does not convert from
/// (said once at `error`), build the engine their row built then, and none declares a mount.
#[tracing_test::traced_test]
#[test]
fn a_paper_account_that_states_no_currency_is_the_engine_it_was() {
    let no_row = oanda_paper(USDJPY, &[], None);
    assert_eq!(hash_of(&no_row), NO_ROW_HASH, "the no-row paper engine moved");
    assert_eq!(no_row.quote_asset, vike_execution::execution_engine::DEFAULT_QUOTE_ASSET);
    assert!(!no_row.account.is_foreign_quoted(no_row.symbol), "no fx book");

    let plain = paper_row_stating(USDJPY, None);
    let unstated = oanda_paper(USDJPY, &[], Some(&plain));
    assert!(!logs_contain("account_currency"), "nothing is said of a fact no row states");
    let euro = oanda_paper(USDJPY, &[], Some(&paper_row_stating(USDJPY, Some("EUR"))));
    assert!(
        logs_contain("states `account_currency = EUR`"),
        "the fact that is not honoured is said"
    );
    assert_eq!(hash_of(&euro), hash_of(&unstated), "a row stating EUR is the row stating nothing");
    assert!(!euro.account.is_foreign_quoted(euro.symbol), "no fx book");
    assert!(logs_contain("USDJPY is quoted in JPY"), "and its book still refuses the mount");
}

/// The state hash of `paper_engine(Oanda, "USDJPY", Default, &[], None, None)` on the one paper balance at
/// [`T0`], taken on `origin/main` at `6a2326799a` (before decision 0243's paper phase 3).
const NO_ROW_HASH: u64 = 15_851_376_340_279_841_699;

/// **5c: what a row stating `USD` does not open.** A cross (`EURJPY`: the dollar is in neither code) and a
/// foreign-quoted LEG beside a dollar mount keep the paper account they had: no currency told, no mount declared,
/// the `error` line of the start, and a book that rejects the order.
#[tracing_test::traced_test]
#[test]
fn a_row_stating_usd_opens_neither_a_cross_nor_a_foreign_quoted_leg() {
    let cross = paper_row_stating("EURJPY", Some("USD"));
    let mut engine = oanda_paper("EURJPY", &[], Some(&cross));
    assert!(logs_contain("EURJPY is quoted in JPY"));
    assert!(!logs_contain("is booked in USD through its own price"));
    assert_eq!(
        engine.quote_asset,
        vike_execution::execution_engine::DEFAULT_QUOTE_ASSET,
        "the ledger is told nothing"
    );
    assert!(!engine.account.is_foreign_quoted(engine.symbol), "no fx book");
    assert_eq!(
        hash_of(&engine),
        hash_of(&oanda_paper("EURJPY", &[], Some(&paper_row_stating("EURJPY", None))))
    );
    // 100 units: this ledger is at par (yen read as dollars), so the usual 1_000 is past its margin
    let small =
        |request: vike_model::OrderRequest| vike_model::OrderRequest { qty: 100.0, ..request };
    assert_eq!(verdict(&mut engine, &small(limit("cross", "EURJPY", 1, 160.0, false))), None);
    assert!(book_answers(&mut engine, "EURJPY", (159.99, 160.01), T0 + 1).1, "its book refuses it");

    // a dollar mount with a yen leg: the mount is what it was, the leg's book refuses the leg
    let legs = ["GBPJPY".to_string()];
    let mount = paper_row_stating("EURUSD", Some("USD"));
    let mut engine = oanda_paper("EURUSD", &legs, Some(&mount));
    assert!(logs_contain("GBPJPY is quoted in JPY"));
    assert!(engine.account.quote_currency_of("GBPJPY".into()).is_none(), "a leg is never declared");
    assert_eq!(verdict(&mut engine, &small(limit("leg", "GBPJPY", 1, 190.0, false))), None);
    assert!(
        book_answers(&mut engine, "GBPJPY", (189.99, 190.01), T0 + 1).1,
        "the leg's book refuses it"
    );
}

/// **5c: a `paper` account whose row states `USD`, mounted on `USDJPY`, is booked in dollars through the pair's own
/// price.** The start says so once at `info` (never the refusal line), the ledger is told `USD` and the mount is
/// declared quoted in `JPY` with no rate. Until the node's first rate an opening order is denied `quote-rate-stale`
/// and a position a restart put back can still be closed; with the rate (dollars per yen, `1/150`) the book fills
/// the pair in yen and the account books the round trip in dollars, `1/150` of what a ledger at par booked.
#[tracing_test::traced_test]
#[test]
fn a_paper_account_stating_usd_books_its_own_mark_mount_in_dollars() {
    use vike_model::RefusalOrderDenial::QuoteRateStale;
    let jpy = vike_model::Asset::from_word("JPY").expect("an asset code");
    let policy = paper_row_stating(USDJPY, Some("USD"));

    let mut engine = oanda_paper(USDJPY, &[], Some(&policy));
    assert!(logs_contain("is booked in USD through its own price"));
    assert!(!logs_contain("USDJPY is quoted in JPY"), "the book takes it: no refusal line");
    assert_eq!(engine.quote_asset, vike_model::Asset::USD);
    assert_eq!(engine.account.quote_currency_of(engine.symbol), Some(jpy));
    assert!(engine.account.quote_unrated(engine.symbol), "declared, and no rate invented");

    // before the first rate: fail closed, and never a trapped position
    assert_eq!(
        verdict(&mut engine, &limit("early", USDJPY, 1, 150.5, false)),
        Some(QuoteRateStale)
    );
    let restored = vike_model::events::FillEvent {
        trade_id: "restored".into(),
        order_client_id: Default::default(),
        venue: Venue::Oanda,
        symbol: USDJPY.into(),
        side: 1,
        last_qty: 1_000.0,
        last_price: 150.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: T0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    assert!(
        vike_order_sessions::test_support::in_table(|| engine.account.apply_fill(&restored))
            .applied()
    );
    assert_eq!(
        verdict(&mut engine, &limit("close", USDJPY, -1, 149.5, true)),
        None,
        "a covered close"
    );

    // the node's first rate (`TradeLeaseRegistry::lookup` stamps it off the pair's own price), on a fresh engine
    let (engine, buy, sell) = own_mark_round_trip(&policy);
    let rate = OWN_MARK_RATE;
    assert_eq!(
        (buy.commission_asset, sell.commission_asset),
        (Some(jpy), Some(jpy)),
        "stated in yen"
    );
    let yen = 1_000.0 * (sell.last_price - buy.last_price);
    assert!(yen > 900.0, "the pair's own prices, in yen: {yen}");
    let account = &engine.account;
    assert!(
        (account.realized_pnl - yen * rate).abs() < 1e-9,
        "{} dollars, never the {yen} a ledger at par booked",
        account.realized_pnl
    );
    let commissions = (buy.commission + sell.commission) * rate;
    assert!((account.commissions_paid - commissions).abs() < 1e-9, "{}", account.commissions_paid);
}

/// Dollars per yen of [`own_mark_round_trip`]'s one rate: USDJPY at 150.
const OWN_MARK_RATE: f64 = 1.0 / 150.0;

/// A round trip of 1,000 on the `USDJPY` mount of oanda's default `paper` account under `policy` (a row stating
/// `USD`), on a fresh engine rated at [`OWN_MARK_RATE`]: a buy filled near 150.01 and a reduce-only sell near
/// 150.99. The engine after both fills, and the two fills its book stated.
fn own_mark_round_trip(
    policy: &AdapterPolicy,
) -> (EngineBoxed, vike_model::events::FillEvent, vike_model::events::FillEvent) {
    own_mark_round_trip_on(Venue::Oanda, policy)
}

/// [`own_mark_round_trip`] on `venue`'s default `paper` account.
fn own_mark_round_trip_on(
    venue: Venue,
    policy: &AdapterPolicy,
) -> (EngineBoxed, vike_model::events::FillEvent, vike_model::events::FillEvent) {
    let jpy = vike_model::Asset::from_word("JPY").expect("an asset code");
    let mut engine = paper_on(venue, USDJPY, &[], Some(policy));
    let order = |id: &str, side: i32, price: f64, reduce_only: bool| vike_model::OrderRequest {
        venue,
        ..limit(id, USDJPY, side, price, reduce_only)
    };
    let rated = vike_execution::SymbolAdmission {
        route_key: engine.route_key,
        symbol: USDJPY.into(),
        grid: vike_model::SymbolGrid::default(),
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: Some(jpy),
        quote_rate: Some(OWN_MARK_RATE),
        rate_as_of_ms: Some(T0),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    };
    assert_eq!(engine.admit_symbol(&rated), vike_execution::AdmitOutcome::Mounted);
    assert_eq!(verdict(&mut engine, &order("buy", 1, 150.02, false)), None, "the rate lifts it");
    let (bought, rejected) = book_answers(&mut engine, USDJPY, (149.99, 150.01), T0 + 1);
    assert!(!rejected, "the book takes its own-mark pair");
    assert_eq!(verdict(&mut engine, &order("sell", -1, 150.98, true)), None);
    let (sold, _) = book_answers(&mut engine, USDJPY, (150.99, 151.01), T0 + 2);
    let ([buy], [sell]) = (&bought[..], &sold[..]) else {
        panic!("one fill a side: {bought:?} {sold:?}")
    };
    (engine, buy.clone(), sell.clone())
}

/// `policy` with oanda's default account's strategies stating `commission` (decision 0327: the account's costs).
fn stating_commission(
    mut policy: AdapterPolicy,
    commission: vike_model::Commission,
) -> AdapterPolicy {
    let account = AccountRef { venue: Venue::Oanda, label: AccountLabel::Default };
    let costs =
        vike_model::Costs { commission, commission_set: true, slippage: None, slippage_set: false };
    policy.paper.costs.insert(account, costs);
    policy
}

/// **A money amount the mount's strategies state (`per_order`, `per_contract`) is the account's money**
/// (`vike_model::Commission::is_in_account_currency`): on the own-mark `USDJPY` mount of a `USD` account each order
/// pays exactly the one dollar stated, its fill states `USD`, and no rate touches it (a yen an order at `1/150`
/// before). A PERCENT its strategies state is priced on the fill's value, so it stays in yen and is booked through
/// the rate, as the venue's lane is
/// ([`a_paper_account_stating_usd_books_its_own_mark_mount_in_dollars`], whose account states no commission).
#[test]
fn an_own_mark_mount_books_a_stated_money_amount_commission_in_dollars_as_stated() {
    let (usd, jpy) = (vike_model::Asset::USD, vike_model::Asset::from_word("JPY").expect("a code"));
    let row = || paper_row_stating(USDJPY, Some("USD"));

    let per_order = stating_commission(row(), vike_model::Commission::per_order(1.0));
    let (engine, buy, sell) = own_mark_round_trip(&per_order);
    assert_eq!(
        engine.account.commissions_paid.to_bits(),
        2.0_f64.to_bits(),
        "one dollar an order, never one yen at the rate: {}",
        engine.account.commissions_paid
    );
    assert_eq!((buy.commission, sell.commission), (1.0, 1.0), "the fill law's number, as stated");
    assert_eq!((buy.commission_asset, sell.commission_asset), (Some(usd), Some(usd)));

    let percent = stating_commission(row(), vike_model::Commission::percent(0.1));
    let (engine, buy, sell) = own_mark_round_trip(&percent);
    assert_eq!((buy.commission_asset, sell.commission_asset), (Some(jpy), Some(jpy)), "in yen");
    let (yen, dollars) = (buy.commission + sell.commission, engine.account.commissions_paid);
    assert!(yen > 250.0, "0.1% of some 150,000 yen a side: {yen}");
    assert!(dollars > 0.0 && dollars < yen / 100.0, "booked through the rate: {dollars} of {yen}");
}

/// **The money amount of the venue's commission table is the money the venue documents it in** (the owner's word of
/// 2026-12-27, «usd»): ibkr charges FX 0.2 bps with a minimum of 2.00 DOLLARS (`vike_venues::commission_currency_for_row`).
/// On the own-mark `USDJPY` mount of a `USD` account whose strategies state no commission, 0.2 bps of some 150,000 yen
/// is 3 yen, under the minimum: each order pays two dollars. The book hears the engine's rate
/// (`vike_execution::ExecutionClient::on_quote_rate`), writes the minimum in yen at it (300 at `1/150`) and states
/// its fill's commission in yen as every schedule's, which the account books through the rate (3 yen an order,
/// two cents, before: the row's 2.00 read as yen sat under its rate term).
#[test]
fn an_own_mark_mount_books_the_venue_tables_minimum_in_the_dollars_it_is_documented_in() {
    crate::test_kept_rows::hold_ibkr();
    let jpy = vike_model::Asset::from_word("JPY").expect("a code");
    let policy = paper_row_on(Venue::Ibkr, USDJPY, Some("USD"));
    let (engine, buy, sell) = own_mark_round_trip_on(Venue::Ibkr, &policy);
    assert_eq!((buy.commission_asset, sell.commission_asset), (Some(jpy), Some(jpy)), "in yen");
    for fill in [&buy, &sell] {
        assert!(
            (fill.commission - 2.0 / OWN_MARK_RATE).abs() < 1e-9,
            "two dollars in yen at the rate, 300: {}",
            fill.commission
        );
    }
    assert!(
        (engine.account.commissions_paid - 4.0).abs() < 1e-9,
        "two dollars an order, never the row read as yen: {}",
        engine.account.commissions_paid
    );

    // a commission its strategies state is theirs, whatever the row names: a percent stays the quote's money
    let account = AccountRef { venue: Venue::Ibkr, label: AccountLabel::Default };
    let mut stated = paper_row_on(Venue::Ibkr, USDJPY, Some("USD"));
    let commission = vike_model::Commission::percent(0.1);
    let costs =
        vike_model::Costs { commission, commission_set: true, slippage: None, slippage_set: false };
    stated.paper.costs.insert(account, costs);
    let (engine, buy, sell) = own_mark_round_trip_on(Venue::Ibkr, &stated);
    let yen = buy.commission + sell.commission;
    assert!(yen > 250.0, "0.1% of some 150,000 yen a side: {yen}");
    assert!(
        (engine.account.commissions_paid - yen * OWN_MARK_RATE).abs() < 1e-9,
        "booked through the rate: {}",
        engine.account.commissions_paid
    );
}
