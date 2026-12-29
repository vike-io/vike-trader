//! Pure parse tests for the SOCKET `ReconcileClient`'s report parsers (decision 0140) — NO network:
//! CONSTRUCTED ibapi rows go straight into `vike_ibkr::reconcile::socket`'s pure `parse_socket_*` and
//! `resolve_conid` functions. The counterpart of `tests/ibkr_reconcile_parse.rs` (the cpapi
//! bodies): conId + account filtering, canonical-symbol stamping, the exec-client-id filter on
//! executions, the permId join of an open order to its status, the commission join by execution
//! id, the flat row for an absent symbol (and the ERROR for a read that never names the account), the
//! BASE ledger rule, and the refusal of an
//! ambiguous conId.
//!
//! Behind `ibkr` (the umbrella the socket reconcile module compiles under); the CI lane
//! `cargo test -p vike-ibkr --features ibkr` compiles it.
#![cfg(feature = "ibkr")]

use ibapi::accounts::{AccountSummary, Position};
use ibapi::contracts::{Contract, ContractDetails, Currency};
use ibapi::orders::{
    Action, CommissionAndFeesReport, Execution, ExecutionData, ExecutionSide, Executions,
    Liquidity, Order, OrderData, OrderState, OrderStatus, OrderStatusKind, Orders,
};
use vike_ibkr::reconcile::socket::{
    fill_reports_for, ledger_account_for, order_reports_for, parse_socket_balance,
    parse_socket_fill_reports, parse_socket_order_reports, parse_socket_position_reports,
    plan_targets, position_reports_for, resolve_conid,
};
use vike_model::Venue;
use vike_model::events::{LiquiditySide, PositionSide};
use vike_model::{OrderStatus as Fsm, OrderType};
use vike_order_sessions::test_support::{key, table};

const CONID: i32 = 265598; // AAPL
const OTHER_CONID: i32 = 76792991; // TSLA
const SYMBOL: &str = "AAPL.SMART.USD";
const ACCOUNT: &str = "DU1234567";
const EXECUTION_CLIENT: i32 = 7;

fn contract(conid: i32) -> Contract {
    Contract { contract_id: conid, currency: Currency::from("USD"), ..Contract::default() }
}

// --- resolve_conid --------------------------------------------------------------------------------

/// One conId, repeated per exchange row, is one contract; two different ones are refused (never the
/// first); none is refused.
#[test]
fn the_conid_is_unique_or_refused() {
    let row = |id| ContractDetails { contract: contract(id), ..ContractDetails::default() };
    assert_eq!(resolve_conid(&[row(CONID), row(CONID)], SYMBOL), Ok(CONID));
    let many = resolve_conid(&[row(CONID), row(OTHER_CONID)], SYMBOL).unwrap_err();
    assert!(many.contains("2 contracts"), "{many}");
    assert!(resolve_conid(&[], SYMBOL).is_err());
    assert!(resolve_conid(&[row(0)], SYMBOL).is_err(), "a zero conId names no contract");
}

// --- parse_socket_order_reports -------------------------------------------------------------------

fn open_order(order_id: i32, perm_id: i64, conid: i32, account: &str) -> Orders {
    Orders::OpenOrder(OrderData {
        contract: contract(conid),
        order: Order {
            order_id,
            perm_id,
            action: Action::Buy,
            total_quantity: 100.0,
            order_type: Some(ibapi::orders::OrderType::Limit),
            limit_price: Some(150.0),
            order_ref: "vt-order-client-id-1".to_string(),
            account: account.to_string(),
            ..Order::default()
        },
        order_state: OrderState { status: OrderStatusKind::PreSubmitted, ..OrderState::default() },
    })
}

fn status(
    order_id: i32,
    perm_id: i64,
    kind: OrderStatusKind,
    filled: f64,
    remaining: f64,
) -> Orders {
    Orders::OrderStatus(OrderStatus {
        order_id,
        perm_id,
        status: kind,
        filled,
        remaining,
        average_fill_price: Some(149.5),
        ..OrderStatus::default()
    })
}

/// Every field of a resting limit order, its status joined by permId, filtered to the account and
/// the conId (another contract's order and another account's are not reported).
#[test]
fn an_open_order_reports_every_field_with_its_joined_status() {
    let rows = vec![
        open_order(11, 9001, CONID, ACCOUNT),
        status(11, 9001, OrderStatusKind::Submitted, 40.0, 60.0),
        open_order(12, 9002, OTHER_CONID, ACCOUNT),
        open_order(13, 9003, CONID, "DU7654321"),
    ];
    let r = parse_socket_order_reports(&rows, ACCOUNT, CONID, SYMBOL, &table());
    assert_eq!(r.len(), 1, "{r:?}");
    let o = &r[0];
    assert_eq!((o.venue, o.symbol.as_str()), (Venue::Ibkr, SYMBOL));
    assert_eq!(o.venue_order_id.as_str(), "11", "the numeric id the exec path binds");
    assert_eq!(o.order_client_id, Some(key("vt-order-client-id-1")));
    assert_eq!(o.side, 1);
    assert_eq!(o.order_type, OrderType::Limit);
    assert_eq!((o.qty, o.filled_qty, o.average_price), (100.0, 40.0, 149.5));
    assert_eq!(o.status, Fsm::PartiallyFilled, "Submitted with 0 < filled < total");
}

/// Two API clients may each own an order id 11; the permId keeps their statuses apart. With no
/// status row the order's own state answers, nothing filled.
#[test]
fn the_status_join_is_by_perm_id_not_the_per_order_client_id() {
    let rows = vec![
        open_order(11, 9001, CONID, ACCOUNT),
        // Another client's order 11 (permId 7777) is filled; it must not colour ours.
        status(11, 7777, OrderStatusKind::Filled, 100.0, 0.0),
    ];
    let r = parse_socket_order_reports(&rows, ACCOUNT, CONID, SYMBOL, &table());
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].status, Fsm::Accepted, "the OrderData's own PreSubmitted");
    assert_eq!((r[0].filled_qty, r[0].average_price), (0.0, 0.0));
}

/// Every sell action is -1, a blank order ref is no order client id, a pending cancel stays one.
#[test]
fn a_sell_with_no_ref_pending_cancel() {
    let Orders::OpenOrder(mut od) = open_order(21, 0, CONID, ACCOUNT) else { unreachable!() };
    od.order.action = Action::SellShort;
    od.order.order_ref.clear();
    od.order.order_type = Some(ibapi::orders::OrderType::Market);
    let rows =
        vec![Orders::OpenOrder(od), status(21, 0, OrderStatusKind::PendingCancel, 0.0, 100.0)];
    let r = parse_socket_order_reports(&rows, ACCOUNT, CONID, SYMBOL, &table());
    assert_eq!(r[0].side, -1);
    assert_eq!(r[0].order_client_id, None);
    assert_eq!(r[0].order_type, OrderType::Market);
    assert_eq!(r[0].status, Fsm::PendingCancel, "joined by order id when IB sent no permId");
}

/// **A ref the operator typed by hand is reported verbatim** (plan D's N5″-4 golden): the reconcile names every order
/// and fill of the account on the contract by the text IB holds (that text's key), with no shape check (the exec path's
/// `OwnOrders::owns` has one), beside the numeric id.
#[test]
fn a_hand_typed_ref_is_reported_verbatim() {
    let Orders::OpenOrder(mut od) = open_order(31, 9031, CONID, ACCOUNT) else { unreachable!() };
    od.order.order_ref = "my hedge".to_string();
    let r = parse_socket_order_reports(&[Orders::OpenOrder(od)], ACCOUNT, CONID, SYMBOL, &table());
    assert_eq!(
        (r[0].venue_order_id.as_str(), &r[0].order_client_id),
        ("31", &Some(key("my hedge")))
    );
    let Executions::ExecutionData(mut ed) =
        fill("0005.01", EXECUTION_CLIENT, CONID, ExecutionSide::Bought)
    else {
        unreachable!()
    };
    ed.execution.order_ref = "my hedge".to_string();
    let rows = [Executions::ExecutionData(ed)];
    let f = parse_socket_fill_reports(&rows, EXECUTION_CLIENT, ACCOUNT, CONID, SYMBOL, 0, &table());
    assert_eq!(
        (f[0].venue_order_id.as_str(), &f[0].order_client_id),
        ("11", &Some(key("my hedge")))
    );
}

/// The trailing if-touched pair the socket builds reads back as a `trailing_take_profit` (`TRAIL MIT` with no offset,
/// `TRAIL LIT` with one), a percent `TRAIL` (`trailingPercent`, no `auxPrice`) as a `trailing`, and the older codes keep
/// their twins.
#[test]
fn the_trailing_if_touched_codes_and_a_percent_trail_read_back_as_their_kinds() {
    for (code, percent, want) in [
        ("TRAIL MIT", None, OrderType::TrailingTakeProfit),
        ("TRAIL LIT", None, OrderType::TrailingTakeProfit),
        ("TRAIL", Some(1.5), OrderType::Trailing),
        ("TRAIL LIMIT", None, OrderType::TrailingLimit),
    ] {
        let Orders::OpenOrder(mut od) = open_order(31, 0, CONID, ACCOUNT) else { unreachable!() };
        od.order.order_type = code.parse().ok();
        od.order.limit_price = None;
        od.order.trailing_percent = percent;
        let r =
            parse_socket_order_reports(&[Orders::OpenOrder(od)], ACCOUNT, CONID, SYMBOL, &table());
        assert_eq!(r[0].order_type, want, "{code}");
    }
}

/// The terms each TWS code states, `(price, trigger_price, trail, trail_percent)`, off the row IB echoes: `lmtPrice` only
/// where the code has a limit of OURS (an unset one echoed as 0 is none, and a trailing code's or an `MTL`'s limit is the
/// venue's), `auxPrice` as a stop's trigger or a trailing code's amount (none under a `trailingPercent`), never the moving
/// `trailStopPrice`, a peg's offset or an unknown code's figures.
#[test]
fn each_code_states_the_terms_it_has_and_no_echoed_figure_it_lacks() {
    type Terms = (Option<f64>, Option<f64>, Option<f64>, Option<f64>);
    let none: Terms = (None, None, None, None);
    // (code, lmtPrice, auxPrice, trailingPercent, the terms stated)
    let cases = [
        ("LMT", Some(150.0), None, None, (Some(150.0), None, None, None)),
        ("LOC", Some(150.0), None, None, (Some(150.0), None, None, None)),
        ("LMT", Some(0.0), None, None, none),
        ("MKT", Some(0.0), None, None, none),
        ("MOC", None, None, None, none),
        ("STP", Some(0.0), Some(180.0), None, (None, Some(180.0), None, None)),
        ("STP", None, Some(f64::NAN), None, none),
        ("STP LMT", Some(179.5), Some(180.0), None, (Some(179.5), Some(180.0), None, None)),
        ("MIT", Some(0.0), Some(180.0), None, (None, Some(180.0), None, None)),
        ("LIT", Some(181.0), Some(180.0), None, (Some(181.0), Some(180.0), None, None)),
        ("LIT", Some(0.0), Some(180.0), None, none),
        ("MTL", Some(150.25), None, None, none),
        ("TRAIL", Some(0.0), Some(2.5), None, (None, None, Some(2.5), None)),
        ("TRAIL", None, None, Some(1.5), (None, None, None, Some(1.5))),
        ("TRAIL", None, Some(2.25), Some(1.5), (None, None, None, Some(1.5))),
        ("TRAIL LIMIT", Some(147.25), Some(2.5), None, (None, None, Some(2.5), None)),
        ("TRAIL MIT", Some(0.0), Some(2.5), None, (None, None, Some(2.5), None)),
        ("TRAIL LIT", Some(147.0), None, Some(1.5), (None, None, None, Some(1.5))),
        ("PEG MID", Some(0.0), Some(-0.01), None, none),
        ("REL", None, Some(0.01), None, none),
        ("PEG BEST", None, None, None, none),
        ("VWAP", Some(150.0), Some(1.0), None, none),
        // No type sent (ibapi 6's `None`, ibapi 5's `""`): no code, so no term.
        ("", Some(150.0), Some(180.0), None, none),
    ];
    for (code, lmt, aux, pct, want) in cases {
        let Orders::OpenOrder(mut od) = open_order(41, 0, CONID, ACCOUNT) else { unreachable!() };
        od.order.order_type = code.parse().ok();
        od.order.limit_price = lmt;
        od.order.aux_price = aux;
        od.order.trailing_percent = pct;
        od.order.trail_stop_price = Some(147.5); // the moving stop: never a term
        od.order.limit_price_offset = Some(0.25);
        let rows = [Orders::OpenOrder(od)];
        let r = &parse_socket_order_reports(&rows, ACCOUNT, CONID, SYMBOL, &table())[0];
        assert_eq!(
            (r.price, r.trigger_price, r.trail, r.trail_percent),
            want,
            "{code} {lmt:?} {aux:?}"
        );
    }
}

// --- parse_socket_fill_reports --------------------------------------------------------------------

fn fill(exec_id: &str, client_id: i32, conid: i32, side: ExecutionSide) -> Executions {
    Executions::ExecutionData(ExecutionData {
        request_id: 1,
        contract: contract(conid),
        execution: Execution {
            order_id: 11,
            client_id,
            execution_id: exec_id.to_string(),
            account: ACCOUNT.to_string(),
            side,
            shares: 40.0,
            price: 149.5,
            order_ref: "vt-order-client-id-1".to_string(),
            last_liquidity: Liquidity::AddedLiquidity,
            ..Execution::default()
        },
    })
}

fn commission(exec_id: &str, amount: f64) -> Executions {
    Executions::CommissionAndFeesReport(CommissionAndFeesReport {
        execution_id: exec_id.to_string(),
        commission_and_fees: amount,
        currency: "USD".to_string(),
        ..CommissionAndFeesReport::default()
    })
}

/// The exec client's fill on the conId, with its commission joined by execution id (here the
/// commission arrives FIRST), stamped with the read time. Another client's fill, another
/// contract's, and an id-less row are not reported.
#[test]
fn a_fill_is_the_execution_clients_with_its_commission() {
    let rows = vec![
        commission("0001.01", 1.25),
        fill("0001.01", EXECUTION_CLIENT, CONID, ExecutionSide::Bought),
        fill("0002.01", 99, CONID, ExecutionSide::Bought),
        fill("0003.01", EXECUTION_CLIENT, OTHER_CONID, ExecutionSide::Bought),
        fill("", EXECUTION_CLIENT, CONID, ExecutionSide::Bought),
    ];
    let r =
        parse_socket_fill_reports(&rows, EXECUTION_CLIENT, ACCOUNT, CONID, SYMBOL, 42, &table());
    assert_eq!(r.len(), 1, "{r:?}");
    let f = &r[0];
    assert_eq!(f.trade_id, "0001.01");
    assert_eq!(f.venue_order_id.as_str(), "11");
    assert_eq!(f.order_client_id, Some(key("vt-order-client-id-1")));
    assert_eq!((f.side, f.last_qty, f.last_price), (1, 40.0, 149.5));
    assert_eq!((f.commission, vike_model::asset_word(&f.commission_asset)), (1.25, "USD"));
    assert_eq!(f.liquidity_side, LiquiditySide::Maker);
    assert_eq!((f.symbol.as_str(), f.timestamp), (SYMBOL, 42));
}

/// A sold fill with no commission report yet: -1, `0.0` in the contract's currency, taker.
#[test]
fn a_fill_without_its_commission_is_zero_in_the_contracts_currency() {
    let Executions::ExecutionData(mut ed) =
        fill("0004.01", EXECUTION_CLIENT, CONID, ExecutionSide::Sold)
    else {
        unreachable!()
    };
    ed.execution.last_liquidity = Liquidity::RemovedLiquidity;
    let r = parse_socket_fill_reports(
        &[Executions::ExecutionData(ed)],
        EXECUTION_CLIENT,
        ACCOUNT,
        CONID,
        SYMBOL,
        0,
        &table(),
    );
    assert_eq!(r[0].side, -1);
    assert_eq!((r[0].commission, vike_model::asset_word(&r[0].commission_asset)), (0.0, "USD"));
    assert_eq!(r[0].liquidity_side, LiquiditySide::Taker);
}

/// A fill row with no price or no quantity (ibapi reads an empty field as `0.0`) is refused, never a fill of our
/// order at 0; the intact row beside it is still reported.
#[test]
fn a_fill_with_no_price_or_no_quantity_is_refused() {
    let with = |exec_id: &str, shares: f64, price: f64| {
        let Executions::ExecutionData(mut ed) =
            fill(exec_id, EXECUTION_CLIENT, CONID, ExecutionSide::Bought)
        else {
            unreachable!()
        };
        ed.execution.shares = shares;
        ed.execution.price = price;
        Executions::ExecutionData(ed)
    };
    let rows = vec![
        with("0005.01", 40.0, 0.0),
        with("0006.01", 0.0, 149.5),
        with("0007.01", 40.0, f64::NAN),
        with("0008.01", 40.0, 149.5),
    ];
    let r = parse_socket_fill_reports(&rows, EXECUTION_CLIENT, ACCOUNT, CONID, SYMBOL, 0, &table());
    let ids: Vec<String> = r.iter().map(|f| f.trade_id.to_string()).collect();
    assert_eq!(ids, ["0008.01"], "{r:?}");
}

// --- parse_socket_position_reports ----------------------------------------------------------------

/// `multiplier` as IB's text; `""` is none sent (ibapi 6's `None`), which the parser reads as a share's `1`.
fn position(conid: i32, account: &str, qty: f64, avg_cost: f64, multiplier: &str) -> Position {
    Position {
        account: account.to_string(),
        contract: Contract { multiplier: multiplier.parse().ok(), ..contract(conid) },
        position: qty,
        average_cost: avg_cost,
    }
}

/// The signed net position on the conId and the account; another contract's and another
/// account's are not this symbol's.
#[test]
fn a_position_is_signed_and_filtered() {
    let rows = vec![
        position(CONID, ACCOUNT, -25.0, 151.0, ""),
        position(OTHER_CONID, ACCOUNT, 5.0, 200.0, ""),
        position(CONID, "DU7654321", 9.0, 1.0, ""),
    ];
    let r = parse_socket_position_reports(&rows, ACCOUNT, CONID, SYMBOL).unwrap();
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!((r[0].qty, r[0].average_price), (-25.0, 151.0));
    assert_eq!(r[0].position_side, PositionSide::Both);
    assert_eq!(r[0].symbol, SYMBOL);
}

/// IB's `average_cost` is per CONTRACT: an option at multiplier 100 reports the premium times 100.
#[test]
fn the_average_cost_is_divided_by_the_multiplier() {
    let r = parse_socket_position_reports(
        &[position(CONID, ACCOUNT, 2.0, 350.0, "100")],
        ACCOUNT,
        CONID,
        SYMBOL,
    )
    .unwrap();
    assert_eq!(r[0].average_price, 3.5);
}

/// **Never empty**: no row for the symbol is the FLAT zero row, so the diff can see a stale local
/// position the venue has closed — when the read carries the account, or is empty.
#[test]
fn an_absent_symbol_is_the_flat_row() {
    let r = parse_socket_position_reports(
        &[position(OTHER_CONID, ACCOUNT, 5.0, 200.0, "")],
        ACCOUNT,
        CONID,
        SYMBOL,
    );
    assert_eq!(r, Ok(vec![vike_model::PositionStatusReport::flat(Venue::Ibkr, SYMBOL)]));
    assert_eq!(parse_socket_position_reports(&[], ACCOUNT, CONID, SYMBOL).unwrap().len(), 1);
}

/// **A wrong `ACCOUNT` never reads as flat**: a read whose rows are all ANOTHER account's — the
/// configured one never appears — is an error, even when one of them is on our conId.
#[test]
fn a_read_that_never_names_the_account_is_an_error() {
    let rows = vec![
        position(CONID, "DU7654321", 9.0, 1.0, ""),
        position(OTHER_CONID, "DU7654321", 5.0, 200.0, ""),
    ];
    let err = parse_socket_position_reports(&rows, ACCOUNT, CONID, SYMBOL).unwrap_err();
    assert!(err.contains("none for the configured account"), "{err}");
}

// --- parse_socket_balance -------------------------------------------------------------------------

fn ledger(account: &str, tag: &str, currency: &str, value: &str) -> AccountSummary {
    AccountSummary {
        account: account.to_string(),
        tag: tag.to_string(),
        value: value.to_string(),
        currency: currency.to_string(),
    }
}

/// The contract currency's `CashBalance` for this account; else `None`. A non-number is an error,
/// never a guess.
#[test]
fn the_balance_is_the_currencys_cash() {
    let rows = vec![
        ledger(ACCOUNT, "CashBalance", "BASE", "900000.5"),
        ledger(ACCOUNT, "TotalCashBalance", "USD", "1"),
        ledger(ACCOUNT, "CashBalance", "USD", "1000000.25"),
        ledger("DU7654321", "CashBalance", "EUR", "7"),
    ];
    assert_eq!(parse_socket_balance(&rows, ACCOUNT, "USD"), Ok(Some(1_000_000.25)));
    assert_eq!(parse_socket_balance(&rows[1..2], ACCOUNT, "USD"), Ok(None));
    assert!(
        parse_socket_balance(&[ledger(ACCOUNT, "CashBalance", "USD", "n/a")], ACCOUNT, "USD")
            .is_err()
    );
}

/// The BASE block (a converted total) seeds the balance ONLY when its `Currency` row declares the
/// contract's currency as the base. A BASE-only ledger whose base is another currency, or that
/// declares none, is `None`: no seed.
#[test]
fn a_base_only_ledger_seeds_only_its_own_currency() {
    let base_usd = vec![
        ledger(ACCOUNT, "CashBalance", "BASE", "900000.5"),
        ledger(ACCOUNT, "Currency", "BASE", "USD"),
    ];
    assert_eq!(parse_socket_balance(&base_usd, ACCOUNT, "USD"), Ok(Some(900_000.5)));
    assert_eq!(parse_socket_balance(&base_usd, ACCOUNT, "EUR"), Ok(None), "base is not EUR");
    let undeclared = vec![ledger(ACCOUNT, "CashBalance", "BASE", "900000.5")];
    assert_eq!(parse_socket_balance(&undeclared, ACCOUNT, "USD"), Ok(None));
    let says_base = vec![
        ledger(ACCOUNT, "CashBalance", "BASE", "900000.5"),
        ledger(ACCOUNT, "Currency", "BASE", "BASE"),
    ];
    assert_eq!(parse_socket_balance(&says_base, ACCOUNT, "USD"), Ok(None));
}

/// **A foreign cash line is never another currency's seed** (decision 0183, the S0 inventory's IBKR balance
/// site): an account holding 10,000 EUR of cash, whose ledger is read for USD, seeds the USD ledger from its USD
/// cash or from a BASE block that DECLARES USD as the base, and from nothing else. The EUR line moves nothing.
/// The seed's currency is the mounted contract's, which the node anchors the engine's ledger to only when the
/// account's base currency is that same currency.
#[test]
fn a_foreign_cash_line_is_never_a_seed_for_another_currency() {
    let usd_base = vec![
        ledger(ACCOUNT, "CashBalance", "EUR", "10000"),
        ledger(ACCOUNT, "CashBalance", "BASE", "25000"),
        ledger(ACCOUNT, "Currency", "BASE", "USD"),
    ];
    assert_eq!(
        parse_socket_balance(&usd_base, ACCOUNT, "USD"),
        Ok(Some(25_000.0)),
        "the base block"
    );
    assert_eq!(
        parse_socket_balance(&usd_base, ACCOUNT, "EUR"),
        Ok(Some(10_000.0)),
        "EUR's own cash"
    );

    let eur_base = vec![
        ledger(ACCOUNT, "CashBalance", "EUR", "10000"),
        ledger(ACCOUNT, "CashBalance", "BASE", "10000"),
        ledger(ACCOUNT, "Currency", "BASE", "EUR"),
    ];
    assert_eq!(
        parse_socket_balance(&eur_base, ACCOUNT, "USD"),
        Ok(None),
        "no USD cash, base is EUR"
    );
    assert_eq!(parse_socket_balance(&eur_base, ACCOUNT, "EUR"), Ok(Some(10_000.0)));
}

/// Six of the 50 rows the demo Gateway answered `$LEDGER:ALL` with, decoded from the ladder probe's raw protobuf
/// bytes on 2026-10-20 (all 50 said `acct=All`): the account on every row is `All`, the group the request names, and
/// never the account's number. The figures are the ones the probe decoded.
fn gateway_ledger() -> Vec<AccountSummary> {
    vec![
        ledger("All", "Currency", "USD", "USD"),
        ledger("All", "CashBalance", "USD", "1006910.91"),
        ledger("All", "TotalCashBalance", "USD", "1006910.91"),
        ledger("All", "NetLiquidationByCurrency", "USD", "1008594.71"),
        ledger("All", "Currency", "BASE", "BASE"),
        ledger("All", "CashBalance", "BASE", "1006910.91"),
    ]
}

/// **The defect, as the Gateway sends it**: reading the rows under the configured account's own number finds none of
/// them (every pass answered "not reported", silently), while a login that manages only this account reads them under
/// the stamp they carry. An entry with blanks around it, or a blank one, is not a second account.
#[test]
fn the_rows_the_gateway_stamps_all_are_this_accounts_on_a_one_account_login() {
    let rows = gateway_ledger();
    assert_eq!(parse_socket_balance(&rows, ACCOUNT, "USD"), Ok(None), "no row names the account");
    for managed in [vec![ACCOUNT.to_string()], vec![format!(" {ACCOUNT} "), String::new()]] {
        let under = ledger_account_for(&managed, ACCOUNT);
        assert_eq!(under, "All", "{managed:?}");
        assert_eq!(parse_socket_balance(&rows, under, "USD"), Ok(Some(1_006_910.91)));
        assert_eq!(
            parse_socket_balance(&rows, under, "EUR"),
            Ok(None),
            "the BASE block names no currency"
        );
    }
}

/// **A login that manages two accounts is never read from the summed ledger**: IB adds `$LEDGER:ALL` up over every
/// account of the login, so a figure stamped `All` would mix them. The rows are read under the account's own number
/// (the shape the per-account tests above use), which finds none of the `All` rows: not reported.
#[test]
fn a_login_that_manages_two_accounts_reports_no_balance_from_the_summed_ledger() {
    let managed = vec![ACCOUNT.to_string(), "DU7654321".to_string()];
    let under = ledger_account_for(&managed, ACCOUNT);
    assert_eq!(under, ACCOUNT);
    assert_eq!(parse_socket_balance(&gateway_ledger(), under, "USD"), Ok(None));
    let own = [ledger(ACCOUNT, "CashBalance", "USD", "12.5")];
    assert_eq!(
        parse_socket_balance(&own, under, "USD"),
        Ok(Some(12.5)),
        "a row of its own is read"
    );
}

// --- the instruments a pass reads (any-symbol, decision 0173) -------------------------------------

const TSLA: &str = "TSLA.SMART.USD";

fn targets() -> Vec<(i32, String)> {
    vec![(CONID, SYMBOL.to_string()), (OTHER_CONID, TSLA.to_string())]
}

/// The mounted symbol first, then each admitted one pinned to its conId; with nothing admitted the plan is
/// the mounted symbol alone and `resolve` is never asked.
#[test]
fn the_plan_is_the_mounted_symbol_then_each_admitted_one() {
    let never = |_: &str| -> Result<i32, String> { panic!("nothing admitted: nothing to pin") };
    assert_eq!(plan_targets((CONID, SYMBOL), &[], never), Ok(vec![(CONID, SYMBOL.to_string())]));
    let asked = std::cell::RefCell::new(Vec::new());
    let resolve = |s: &str| {
        asked.borrow_mut().push(s.to_string());
        Ok(OTHER_CONID)
    };
    assert_eq!(plan_targets((CONID, SYMBOL), &[TSLA.to_string()], resolve), Ok(targets()));
    assert_eq!(*asked.borrow(), [TSLA]);
}

/// A symbol that resolves to a conId the plan already holds (two spellings of one contract) is read once,
/// under the first spelling; one that cannot be pinned fails the whole plan - a pass never claims a symbol
/// it did not read.
#[test]
fn an_alias_is_read_once_and_an_unpinned_symbol_fails_the_plan() {
    let alias = ["AAPL.NASDAQ.USD".to_string(), TSLA.to_string()];
    let resolve = |s: &str| Ok(if s == TSLA { OTHER_CONID } else { CONID });
    assert_eq!(plan_targets((CONID, SYMBOL), &alias, resolve), Ok(targets()));
    let failing = |_: &str| -> Result<i32, String> { Err("no such contract".into()) };
    assert_eq!(
        plan_targets((CONID, SYMBOL), &[TSLA.to_string()], failing),
        Err("no such contract".to_string())
    );
}

/// ONE account-wide read of each kind, parsed per instrument: an order, a fill and a position on each
/// conId are each reported under their own symbol, and a conId the read does not hold is the flat row.
#[test]
fn one_read_is_parsed_for_every_instrument_the_pass_reads() {
    let orders =
        vec![open_order(11, 9001, CONID, ACCOUNT), open_order(12, 9002, OTHER_CONID, ACCOUNT)];
    let r = order_reports_for(&orders, ACCOUNT, &targets(), &table());
    let seen: Vec<(&str, &str)> =
        r.iter().map(|o| (o.symbol.as_str(), o.venue_order_id.as_str())).collect();
    assert_eq!(seen, [(SYMBOL, "11"), (TSLA, "12")]);

    let fills = vec![
        fill("0001.01", EXECUTION_CLIENT, CONID, ExecutionSide::Bought),
        fill("0002.01", EXECUTION_CLIENT, OTHER_CONID, ExecutionSide::Sold),
    ];
    let r = fill_reports_for(&fills, EXECUTION_CLIENT, ACCOUNT, &targets(), 5, &table());
    let seen: Vec<(&str, String)> =
        r.iter().map(|f| (f.symbol.as_str(), f.trade_id.to_string())).collect();
    assert_eq!(seen, [(SYMBOL, "0001.01".to_string()), (TSLA, "0002.01".to_string())]);

    let positions = vec![position(OTHER_CONID, ACCOUNT, -3.0, 200.0, "")];
    let r = position_reports_for(&positions, ACCOUNT, &targets()).unwrap();
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!((r[0].symbol.as_str(), r[0].qty), (SYMBOL, 0.0), "the mounted symbol is flat");
    assert_eq!((r[1].symbol.as_str(), r[1].qty), (TSLA, -3.0));
}

/// A read that never names the account fails the answer for every instrument, not just the first.
#[test]
fn a_wrong_account_fails_the_positions_of_every_instrument() {
    let rows = vec![position(CONID, "DU7654321", 9.0, 1.0, "")];
    assert!(position_reports_for(&rows, ACCOUNT, &targets()).is_err());
}

/// **The restore's round trip, over the scripted venue.** What IB lists for a door limit a previous daemon placed
/// is adopted with the venue's terms, the engine's diff holds nothing for it, and the engine's own cancel reaches
/// the venue by the order id the exec connection learned, the venue's answer folding the order to `Canceled`.
/// The limit price is the core's to put back: `crates/vike-core/src/runtime/cold/restore.rs`'s `restore_adopt`.
#[cfg(feature = "test-support")]
#[test]
fn a_restored_door_limit_is_adopted_holds_nothing_and_the_engines_cancel_reaches_it() {
    use std::time::{Duration, Instant};

    use vike_bridge_core::smoke::{adopts, restored_limit};
    use vike_execution::recon::{RestoreScope, diff, plan_restore};
    use vike_execution::{
        Account, BalanceMode, Engine, EventBusOutbox, EventHandler, ExecutionClient, Ingest,
        event_channel,
    };
    use vike_ibkr::testing::{IbkrTransportFake, ScriptedInbound};
    use vike_model::RiskLimits;
    use vike_model::events::Event;
    use vike_risk::RiskGate;

    const ORDER_CLIENT_ID: &str = "vt-order-client-id-1";
    let rows = vec![
        open_order(105, 9001, CONID, ACCOUNT),
        status(105, 9001, OrderStatusKind::Submitted, 0.0, 100.0),
    ];
    let orders = order_reports_for(&rows, ACCOUNT, &targets(), &table());
    let scope = RestoreScope {
        venue: "ibkr".into(),
        account: None,
        symbols: vec![SYMBOL.to_string()],
        lists_trigger_orders: false,
        holds_protections: false,
    };
    let plan = plan_restore(
        &scope,
        &[restored_limit(ORDER_CLIENT_ID, "ibkr", SYMBOL)],
        &[key(ORDER_CLIENT_ID)],
        &orders,
        &[],
    );
    assert!(adopts(&plan, ORDER_CLIENT_ID), "{plan:?}");

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(200);
    fake.on_request_open_orders(|| vec![ScriptedInbound::venue_order(105, ORDER_CLIENT_ID, 100.0)]);
    let cancels = fake.cancel_calls();
    let client = vike_ibkr::client_for_test(events, Box::new(fake.clone()));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Ibkr, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Ibkr,
        SYMBOL,
    );
    engine.share_sessions(table());
    engine.client.adopt_restored(&[], &table()); // the gatewayhub's handover: its ledger is empty after a restart

    // What `restore_adopt` does with the plan.
    engine.client.adopt_restored(
        &[vike_execution::RestoredOrder::new(key(ORDER_CLIENT_ID), SYMBOL)],
        &table(),
    );
    assert_eq!(engine.reregister_orders(&plan.adopt), 1);
    let adopted = &engine.registry[&key(ORDER_CLIENT_ID)];
    assert_eq!(adopted.venue_order_id.as_ref().map(|v| v.as_str()), Some("105"));
    assert_eq!((adopted.request.symbol.as_str(), adopted.request.side), (SYMBOL, 1));
    assert_eq!((adopted.request.qty, adopted.filled_qty), (100.0, 0.0));
    assert_eq!(adopted.request.order_type, OrderType::Limit);
    assert_eq!(adopted.status, Fsm::Accepted);

    let local = engine.local_view();
    let held = diff(&orders, &[], &[], &local.as_view(), None);
    assert!(held.is_empty(), "nothing is held for an adopted order: {held:?}");

    // The engine's cancel waits for nothing: the bridge holds it until the connection has learned the order.
    assert!(
        engine.cancel_order(engine.registry.sessions().parse(ORDER_CLIENT_ID)),
        "the registry holds it, so the engine sends the cancel"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while *cancels.lock().unwrap() != [105] {
        assert!(Instant::now() < deadline, "no cancel of the learned order id reached the venue");
        std::thread::sleep(Duration::from_millis(5));
    }
    fake.inject(ScriptedInbound::OrderStatus {
        order_id: 105,
        order_ref: String::new(),
        status: "Cancelled".into(),
    });
    let mut outbox = EventBusOutbox::default();
    while engine.registry[&key(ORDER_CLIENT_ID)].status != Fsm::Canceled {
        assert!(Instant::now() < deadline, "the venue's cancel never folded");
        match rx.try_recv() {
            Ok(Ingest::Event(event)) => {
                assert!(!matches!(event, Event::OrderCancelRejected(_)), "{event:?}");
                engine.on_event(&event, &mut outbox);
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    engine.client.detach();
}
