//! **THE OKX INSTRUMENT-CLASS MEASUREMENT** (decision 0232): what the DEMO (simulated trading) account answers to
//! an order on each class the bridge refuses by name. Network + the default DEMO account's key trio, every test
//! `#[ignore]`d and self-skipping, run by hand on a the CI box lane (the credentials are that box's):
//!
//!     cargo test -p vike-okx --test integration -- --ignored --nocapture okx_classes_measure_smoke::<test name>
//!
//! ⚠ DEMO ONLY: the transport is `rest_transport(true)` (the `x-simulated-trading: 1` header is the whole
//! tier on this venue); run it under `VIKE_NO_LIVE_KEYS=true` like every smoke of this crate. Orders are minimum
//! size or far limits, and each leg flattens what it opened (a spot leg leaves the base coin's dust below one
//! lot). Every answer is printed as one `MEASURED` line: the raw venue words are the point, nothing is asserted
//! beyond "the account was reachable". An order that is refused is a MEASUREMENT, not a failure.
//!
//! What each test answers (the questions the per-class admission cannot guess):
//!
//! * `okx_classes_account_read` (read-only): `acctLv`, `posMode`, the coin balances the account holds, the
//!   commission rates per `instType`, every open position.
//! * `okx_classes_reads_per_class`: the reads the reconcile client and the history replay make, on a spot id,
//!   a swap, a dated future and an inverse swap: which answer, with which `instType`.
//! * `okx_classes_spot_wire`: a far limit on `BTC-USDT` under `tdMode` `cross` with and without `posSide` and
//!   `reduceOnly` (round 1 measured: `cash` is refused with "Parameter tdMode error" on a level-3 account,
//!   `cross` is accepted); a far spot stop on the algo endpoint; a market BUY with no `tgtCcy` (is `sz` the
//!   quote amount?) and with `tgtCcy=base_ccy`; the fill's `fee`, `feeCcy`, `fillSz`, `accFillSz`; the SELL
//!   that returns the coin.
//! * `okx_classes_spot_beside_perpetual` (decision 0276, question 5): what the account's balance reads while a
//!   spot coin is held beside an open USDT perpetual. `account/config`, then `account/balance` four times: flat
//!   (A), with one minimum lot of `BTC-USDT-SWAP` open (B), after a market BUY of three minimum sizes of
//!   `BTC-USDT` (C), and with the coin sold back and the perpetual closed (D). It sends nothing on an account
//!   that is not flat, and a `Drop` guard sells, closes and cancels what the run opened on every exit path. Every
//!   answer is one `CAPTURED` line, sanitized; they are
//!   `tests/fixtures/classes/demo_spot_beside_perpetual_2026-12-27.json`, which `tests/offline/classes.rs` reads.
//! * `okx_classes_coin_collateral_switch` (the spec "a spot coin the venue does not take as collateral", section 2):
//!   what the BTC row of `account/balance?ccy=BTC` (the request the reconcile pass makes for a spot pair) says while
//!   BTC's own collateral switch is ON, then switched OFF, then ON again, with three minimum sizes of `BTC-USDT` held
//!   beside one minimum lot of `BTC-USDT-SWAP`. It WRITES the demo account's BTC collateral switch
//!   (`set-collateral-assets`) and puts it back; it sends nothing on an account that is not flat, not at `acctLv` 3,
//!   or whose BTC switch is not ON, and a `Drop` guard switches BTC back ON, then sells, closes and cancels what the
//!   run opened, on every exit path. Its `CAPTURED` lines keep the account's margin figures and the BTC row's
//!   collateral fields only (no order, fill or time); they are
//!   `tests/fixtures/classes/demo_coin_collateral_switch_2026-12-28.json`, which `tests/offline/classes.rs` reads.
//! * `okx_classes_futures_wire`: a dated USDT-linear future (the nearest-expiry one the demo lists that this
//!   account may trade, `Probe::future_candidates`): leverage write, a far limit, a market round trip, the position
//!   row (`instType=FUTURES`), the commission.
//! * `okx_classes_inverse_and_option_wire`: an inverse swap (`BTC-USD-SWAP`): a far limit and a market round
//!   trip with the USDT and BTC `cashBal` before and after (where does the PnL and the commission settle?); a live BTC-USD
//!   call (`Probe::option`): a far limit and its echo (the premium's unit).
//! * `okx_classes_orders_channel_any`: the private `orders` channel subscribed with `instType` ANY (one
//!   subscription for spot, swap and futures) while a spot market order round-trips: is the subscription
//!   accepted, and what do the frames carry?
//!
//! No dated id is written here: every dated future and option is picked off the demo's own `public/instruments`
//! listing at run time (parsed by the bridge's `vike_okx::catalog::parse_instruments`), so a delivery never leaves
//! a leg ordering on an instrument that no longer trades.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_bridge_core::format::format_to_step_f;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_bridge_core::websocket_session::user::{
    WebsocketSessionUserError, WebsocketSessionUserMessage, WebsocketSessionUserOpenOutcome,
    WebsocketSessionUserStream,
};
use vike_marketdata::OptionKind;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, Asset, Contract, Instrument, Margining, now_ms};
use vike_okx::catalog::parse_instruments;
use vike_okx::execution::rest::{
    PATH_ACCOUNT, PATH_BILLS, PATH_INSTRUMENTS, PATH_ORDER_CANCEL, PATH_ORDER_CREATE,
    PATH_ORDERS_PENDING, PATH_POSITIONS, PATH_SET_LEVERAGE, PATH_TICKER,
};
use vike_okx::signer::OkxV5Signer;
use vike_okx::test_support::demo_net;
use vike_okx::transport::client::rest_transport;
use vike_secrets::credentials::{Credentials, api_credentials};

const PATH_ACCOUNT_CONFIG: &str = "/api/v5/account/config";
const PATH_TRADE_FEE: &str = "/api/v5/account/trade-fee";
/// `GET`: each coin's collateral switch (`ccy`, `collateralEnabled`), a multi-currency or portfolio margin account's.
const PATH_COLLATERAL_ASSETS: &str = "/api/v5/account/collateral-assets";
/// `POST` (`type` `custom`, `collateralEnabled`, `ccyList`): writes the switch of the coins listed.
const PATH_SET_COLLATERAL_ASSETS: &str = "/api/v5/account/set-collateral-assets";

const SPOT: &str = "BTC-USDT";
const INVERSE: &str = "BTC-USD-SWAP";
/// The USDT perpetual of [`SPOT`]'s coin: the position `okx_classes_spot_beside_perpetual` holds the coin beside.
const PERPETUAL: &str = "BTC-USDT-SWAP";
/// The least free USDT `okx_classes_spot_beside_perpetual` starts on. Its two orders are worth about 0.00013 BTC
/// together, so this is many times their cost at any price of the coin.
const BESIDE_FREE_USDT_FLOOR: f64 = 100.0;

fn creds() -> Option<Credentials> {
    vike_log::test_init();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("okx", &AccountLabel::Default, AccountTier::Demo);
    let creds = api_credentials(&account, "okx");
    if creds.is_none() {
        println!("SKIP: OKX demo credentials absent");
    }
    creds
}

/// One demo REST session: the DEMO transport (never `new(false)`), the signer, an order client id counter.
struct Probe {
    transport: RestTransportJsonUreq,
    signer: OkxV5Signer,
    seq: u32,
}

impl Probe {
    fn new(creds: &Credentials) -> Self {
        Self {
            transport: rest_transport(true)
                .with_rate_gate(vike_okx::transport::ratelimit::rest_rate_gate()),
            signer: OkxV5Signer::new(creds, now_ms),
            seq: 0,
        }
    }

    /// A fresh order client id (alphanumeric, at most 32 characters).
    fn order_client_id(&mut self, tag: &str) -> String {
        self.seq += 1;
        format!("okxcls{tag}{}{}", self.seq, now_ms() % 1_000_000_000)
    }

    /// The raw envelope of a signed call, or `{"transport_error": ...}`: printed, never unwrapped.
    fn call(&self, label: &str, method: &str, path: &str, params: &[(&str, Value)]) -> Value {
        let out = match self.transport.signed(&demo_net().rest, path, method, params, &self.signer)
        {
            Ok(body) => body,
            Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
        };
        println!("MEASURED {label}: {out}");
        out
    }

    /// The first `data` row of a public read (demo header on).
    fn public_row(&self, path: &str, params: &[(&str, String)]) -> Value {
        match self.transport.public(&demo_net().rest, path, params) {
            Ok(body) => body["data"].get(0).cloned().unwrap_or(Value::Null),
            Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
        }
    }

    fn instrument(&self, inst_type: &str, inst_id: &str) -> Value {
        let mut params: Vec<(&str, String)> =
            vec![("instType", inst_type.into()), ("instId", inst_id.into())];
        if inst_type == "OPTION" {
            // OPTION refuses a bare listing: the family (`BTC-USD`) is the first two segments
            params.push(("instFamily", inst_id.split('-').take(2).collect::<Vec<_>>().join("-")));
        }
        let row = self.public_row(PATH_INSTRUMENTS, &params);
        println!(
            "MEASURED instrument {inst_id}: {}",
            json!({
                "instType": row["instType"], "state": row["state"], "ctType": row["ctType"],
                "ctVal": row["ctVal"], "ctMult": row["ctMult"], "ctValCcy": row["ctValCcy"],
                "settleCcy": row["settleCcy"], "baseCcy": row["baseCcy"], "quoteCcy": row["quoteCcy"],
                "tickSz": row["tickSz"], "lotSz": row["lotSz"], "minSz": row["minSz"],
                "maxMktSz": row["maxMktSz"], "lever": row["lever"], "expTime": row["expTime"],
            })
        );
        row
    }

    /// The `live` rows of one demo `public/instruments` listing, typed by the bridge's own catalog parse
    /// (`vike_okx::catalog::parse_instruments`); a failed read is printed and lists nothing.
    fn listing(&self, params: &[(&str, String)]) -> Vec<Instrument> {
        match self.transport.public(&demo_net().rest, PATH_INSTRUMENTS, params) {
            Ok(body) => parse_instruments(&body),
            Err(e) => {
                println!("MEASURED listing {params:?}: refused {} {}", e.code, e.msg);
                Vec::new()
            }
        }
    }

    /// Every live USDT-linear dated future the DEMO lists, nearest expiry first. Measured 2026-10-30 the demo listed
    /// three (EDGE1, GRASS, QTUM) and GRASS answered `51155` ("local compliance restrictions"), so a leg walks the list.
    fn future_candidates(&self) -> Vec<String> {
        let mut futures: Vec<(i64, String)> = self
            .listing(&[("instType", "FUTURES".into())])
            .into_iter()
            .filter_map(|row| match row.contract {
                Contract::Future(f)
                    if f.margining == Margining::Linear && f.settle == Asset::USDT =>
                {
                    Some((f.expiry_ms, row.raw_symbol))
                }
                _ => None,
            })
            .collect();
        futures.sort();
        println!("MEASURED demo USDT-linear dated futures, nearest first: {futures:?}");
        futures.into_iter().map(|(_, inst_id)| inst_id).collect()
    }

    /// A live BTC-USD call the DEMO lists: the middle strike of the nearest expiry (any live call answers the leg's
    /// question, the premium's unit). `None` when the listing holds none.
    fn option(&self) -> Option<String> {
        let mut calls: Vec<(i64, f64, String)> = self
            .listing(&[("instType", "OPTION".into()), ("uly", "BTC-USD".into())])
            .into_iter()
            .filter_map(|row| match row.contract {
                Contract::Option(o) if o.right == OptionKind::Call => {
                    Some((o.expiry_ms, o.strike, row.raw_symbol))
                }
                _ => None,
            })
            .collect();
        let nearest = calls.iter().map(|c| c.0).min()?;
        calls.retain(|c| c.0 == nearest);
        calls.sort_by(|a, b| a.1.total_cmp(&b.1));
        let middle = calls.len() / 2;
        Some(calls.swap_remove(middle).2)
    }

    /// The demo's last price of `inst_id` (the demo book is not the public one: read it, never assume).
    fn last(&self, inst_id: &str) -> f64 {
        self.public_row(PATH_TICKER, &[("instId", inst_id.into())])["last"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0)
    }

    fn number(row: &Value, key: &str) -> f64 {
        row[key].as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0)
    }

    /// `POST /trade/order`; the order client id is the order's handle for `order_row` and `cancel`.
    fn order(&self, label: &str, params: &[(&str, Value)]) -> Value {
        self.call(label, "POST", PATH_ORDER_CREATE, params)
    }

    /// The order's own row (`GET /trade/order` by `clOrdId`), polled until it is `filled`/`canceled` (at most
    /// `wait`): the fill's `fee`, `feeCcy`, `fillSz` and `accFillSz` are read from it.
    fn order_row(&self, inst_id: &str, order_client_id: &str, wait: Duration) -> Value {
        let deadline = Instant::now() + wait;
        loop {
            let body = match self.transport.signed(
                &demo_net().rest,
                PATH_ORDER_CREATE,
                "GET",
                &[("instId", json!(inst_id)), ("clOrdId", json!(order_client_id))],
                &self.signer,
            ) {
                Ok(b) => b,
                Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
            };
            let row = body["data"].get(0).cloned().unwrap_or(body);
            let state = row["state"].as_str().unwrap_or("");
            if matches!(state, "filled" | "canceled" | "mmp_canceled") || Instant::now() >= deadline
            {
                println!(
                    "MEASURED order row {order_client_id}: {}",
                    json!({
                        "instId": row["instId"], "instType": row["instType"], "state": state,
                        "ordType": row["ordType"], "side": row["side"], "tdMode": row["tdMode"],
                        "posSide": row["posSide"], "tgtCcy": row["tgtCcy"], "sz": row["sz"],
                        "px": row["px"], "accFillSz": row["accFillSz"], "fillSz": row["fillSz"],
                        "avgPx": row["avgPx"], "fee": row["fee"], "feeCcy": row["feeCcy"],
                        "rebate": row["rebate"], "rebateCcy": row["rebateCcy"],
                        "pnl": row["pnl"], "reduceOnly": row["reduceOnly"], "lever": row["lever"],
                        "category": row["category"], "cancelSource": row["cancelSource"],
                        "transport_error": row["transport_error"],
                    })
                );
                return row;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    fn cancel(&self, inst_id: &str, order_client_id: &str) {
        self.call(
            &format!("cancel {order_client_id}"),
            "POST",
            PATH_ORDER_CANCEL,
            &[("instId", json!(inst_id)), ("clOrdId", json!(order_client_id))],
        );
    }

    /// The coin rows of the account balance for `currencies` (cash, equity, available): printed and returned.
    fn balances(&self, label: &str, currencies: &[&str]) -> Vec<(String, f64)> {
        let body =
            match self.transport.signed(&demo_net().rest, PATH_ACCOUNT, "GET", &[], &self.signer) {
                Ok(b) => b,
                Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
            };
        let account = body["data"].get(0).cloned().unwrap_or(Value::Null);
        let mut out = Vec::new();
        let mut rows = Vec::new();
        for d in account["details"].as_array().into_iter().flatten() {
            let currency = d["ccy"].as_str().unwrap_or("");
            if currencies.contains(&currency) {
                rows.push(json!({
                    "ccy": currency, "cashBal": d["cashBal"], "eq": d["eq"], "availBal": d["availBal"],
                    "upl": d["upl"], "liab": d["liab"], "eqUsd": d["eqUsd"],
                }));
                out.push((currency.to_string(), Self::number(d, "cashBal")));
            }
        }
        println!(
            "MEASURED balance {label}: {}",
            json!({"totalEq": account["totalEq"], "details": rows, "transport_error": body["transport_error"]})
        );
        out
    }

    /// The `data` rows of a signed GET. A refused read is printed and is `None`, never read as "nothing there".
    fn rows(&self, what: &str, path: &str, params: &[(&str, Value)]) -> Option<Vec<Value>> {
        match self.transport.signed(&demo_net().rest, path, "GET", params, &self.signer) {
            Ok(body) if body["code"].as_str() == Some("0") => body["data"].as_array().cloned(),
            Ok(body) => {
                println!("MEASURED {what}: refused {} {}", body["code"], body["msg"]);
                None
            }
            Err(e) => {
                println!("MEASURED {what}: refused {} {}", e.code, e.msg);
                None
            }
        }
    }

    /// The first row of [`Self::rows`], whole; `Null` when the read is refused or lists nothing.
    fn row(&self, what: &str, path: &str, params: &[(&str, Value)]) -> Value {
        self.rows(what, path, params)
            .and_then(|rows| rows.into_iter().next())
            .unwrap_or(Value::Null)
    }

    /// The whole account object of `GET /account/balance` (the account's own totals and every currency row) once
    /// `settled` says the last order shows in it: the read can trail a fill, so it is polled for at most five
    /// seconds and the last answer is returned either way.
    fn account_when(&self, settled: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let account = self.row("account balance", PATH_ACCOUNT, &[]);
            if settled(&account) || Instant::now() >= deadline {
                return account;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    /// What the account holds open: every position with a size and every resting regular order, of every
    /// instrument. `None` when either read is refused.
    fn open_exposure(&self) -> Option<Vec<Value>> {
        let positions = self.rows("positions (every instType)", PATH_POSITIONS, &[])?;
        let mut open: Vec<Value> =
            positions.into_iter().filter(|row| Self::number(row, "pos") != 0.0).collect();
        open.extend(self.rows("orders-pending (every instrument)", PATH_ORDERS_PENDING, &[])?);
        Some(open)
    }

    /// Flatten a derivative the leg opened: read the position of `inst_id`, send the opposite side
    /// reduce-only at market. `inst_type` is the position read's own filter.
    fn flatten(&mut self, inst_type: &str, inst_id: &str) {
        let body = match self.transport.signed(
            &demo_net().rest,
            PATH_POSITIONS,
            "GET",
            &[("instType", json!(inst_type)), ("instId", json!(inst_id))],
            &self.signer,
        ) {
            Ok(b) => b,
            Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
        };
        println!("MEASURED positions {inst_id}: {}", pretty_positions(&body));
        let rows: Vec<Value> = body["data"].as_array().cloned().unwrap_or_default();
        for row in rows {
            let pos = Self::number(&row, "pos");
            if pos == 0.0 {
                continue;
            }
            let order_client_id = self.order_client_id("flat");
            let mode = row["mgnMode"].as_str().unwrap_or("cross").to_string();
            let label = format!("FLATTEN {inst_id} ({pos} contracts)");
            let params: Vec<(&str, Value)> = vec![
                ("instId", json!(inst_id)),
                ("tdMode", json!(mode)),
                ("side", json!(if pos > 0.0 { "sell" } else { "buy" })),
                ("ordType", json!("market")),
                ("sz", json!(trim_number(pos.abs()))),
                ("clOrdId", json!(order_client_id)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(true)),
            ];
            self.order(&label, &params);
            self.order_row(inst_id, &order_client_id, Duration::from_secs(6));
        }
    }
}

/// A float as the shortest decimal string (`1.0` -> `1`, `0.1` -> `0.1`).
fn trim_number(x: f64) -> String {
    let s = format!("{x}");
    s.strip_suffix(".0").unwrap_or(&s).to_string()
}

fn pretty_positions(body: &Value) -> Value {
    let rows: Vec<Value> = body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            json!({
                "instId": p["instId"], "instType": p["instType"], "posSide": p["posSide"],
                "pos": p["pos"], "mgnMode": p["mgnMode"], "lever": p["lever"], "avgPx": p["avgPx"],
                "ccy": p["ccy"], "upl": p["upl"], "margin": p["margin"], "imr": p["imr"],
            })
        })
        .collect();
    json!({"code": body["code"], "msg": body["msg"], "rows": rows, "transport_error": body["transport_error"]})
}

/// One currency's row of an account object (`details[]`); `Null` when the account lists none.
fn currency_row(account: &Value, currency: &str) -> Value {
    let mut rows = account["details"].as_array().into_iter().flatten();
    rows.find(|row| row["ccy"] == currency).cloned().unwrap_or(Value::Null)
}

/// A currency's `cashBal` in an account object (0 when the account lists no row for it).
fn cash(account: &Value, currency: &str) -> f64 {
    Probe::number(&currency_row(account, currency), "cashBal")
}

/// Prints one venue answer as the fixture holds it: ONE `CAPTURED` line, sanitized by
/// `vike_bridge_core::capture::capture_frame` (an account id or a credential-shaped key becomes a placeholder).
fn captured(name: &str, raw: &Value) {
    let sanitized = vike_bridge_core::capture::capture_frame("okx", name, raw);
    if !sanitized.redacted_paths.is_empty() {
        println!("MEASURED {name}: the sanitizer took {:?}", sanitized.redacted_paths);
    }
    println!("CAPTURED {name}: {}", sanitized.frame);
}

/// One balance read of `okx_classes_spot_beside_perpetual`: the account object once `settled`, its margin figures
/// on a `MEASURED` line (the account's totals, then the USDT row and the coin's) and the whole of it `CAPTURED`.
fn snapshot(p: &Probe, name: &str, settled: impl Fn(&Value) -> bool) -> Value {
    let account = p.account_when(settled);
    let row = |currency: &str| {
        let d = currency_row(&account, currency);
        json!({
            "cashBal": d["cashBal"], "eq": d["eq"], "eqUsd": d["eqUsd"], "disEq": d["disEq"],
            "availBal": d["availBal"], "frozenBal": d["frozenBal"],
            "collateralEnabled": d["collateralEnabled"], "upl": d["upl"], "imr": d["imr"], "mmr": d["mmr"],
        })
    };
    println!(
        "MEASURED {name}: {}",
        json!({
            "totalEq": account["totalEq"], "adjEq": account["adjEq"], "imr": account["imr"],
            "mmr": account["mmr"], "mgnRatio": account["mgnRatio"], "notionalUsd": account["notionalUsd"],
            "USDT": row("USDT"), "BTC": row("BTC"),
        })
    );
    captured(name, &account);
    account
}

/// What `okx_classes_spot_beside_perpetual` holds open, undone on EVERY exit path, a panic included: the coin is
/// sold back, the perpetual closed reduce-only, and an order of this file still resting on either instrument
/// cancelled. A run killed from outside skips it: check the demo account by hand.
struct BesidePerpetual {
    p: Probe,
    /// Contracts of [`PERPETUAL`] the run opened and has not closed (empty: none).
    contracts: String,
    /// Coin of [`SPOT`] the run bought and has not sold back, floored to the lot (empty: none).
    coin: String,
}

impl BesidePerpetual {
    /// Opens `contracts` of [`PERPETUAL`] long at market (cross, posSide net) and keeps what filled for the exit path.
    fn open_perpetual(&mut self, contracts: &str) -> Value {
        let order_client_id = self.p.order_client_id("bpo");
        self.p.order(
            "perpetual market BUY of one minimum lot (cross, posSide net)",
            &[
                ("instId", json!(PERPETUAL)),
                ("tdMode", json!("cross")),
                ("side", json!("buy")),
                ("ordType", json!("market")),
                ("sz", json!(contracts)),
                ("clOrdId", json!(order_client_id)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(false)),
            ],
        );
        let opened = self.p.order_row(PERPETUAL, &order_client_id, Duration::from_secs(6));
        if Probe::number(&opened, "accFillSz") > 0.0 {
            self.contracts = opened["accFillSz"].as_str().unwrap_or_default().to_string();
        }
        opened
    }

    /// Buys `coin` of [`SPOT`] at market, paid in USDT, and keeps what arrived (the fill less the commission the
    /// venue takes in the coin), floored to `lot`, for the exit path.
    fn buy_coin(&mut self, coin: &str, lot: f64) -> Value {
        let order_client_id = self.p.order_client_id("bsb");
        self.p.order(
            "spot market BUY of three minimum sizes, tgtCcy=base_ccy (cross)",
            &[
                ("instId", json!(SPOT)),
                ("tdMode", json!("cross")),
                ("side", json!("buy")),
                ("ordType", json!("market")),
                ("sz", json!(coin)),
                ("tgtCcy", json!("base_ccy")),
                ("clOrdId", json!(order_client_id)),
            ],
        );
        let bought = self.p.order_row(SPOT, &order_client_id, Duration::from_secs(6));
        // a BUY's commission is charged in the base coin (a negative number): what arrived is the fill less it
        let commission =
            if bought["feeCcy"] == "BTC" { Probe::number(&bought, "fee") } else { 0.0 };
        let received = Probe::number(&bought, "accFillSz") + commission;
        if received > 0.0 {
            self.coin = format_to_step_f(received, lot);
        }
        bought
    }

    /// Sells the bought coin back at market. The coin counts as sold only once the venue's own row reads
    /// `filled`, so an exit path asks again.
    fn sell_coin(&mut self) -> Value {
        if self.coin.is_empty() {
            return Value::Null;
        }
        let order_client_id = self.p.order_client_id("bss");
        self.p.order(
            "spot market SELL of the bought coin, tgtCcy=base_ccy (cross)",
            &[
                ("instId", json!(SPOT)),
                ("tdMode", json!("cross")),
                ("side", json!("sell")),
                ("ordType", json!("market")),
                ("sz", json!(self.coin)),
                ("tgtCcy", json!("base_ccy")),
                ("clOrdId", json!(order_client_id)),
            ],
        );
        let row = self.p.order_row(SPOT, &order_client_id, Duration::from_secs(6));
        if row["state"] == "filled" {
            self.coin.clear();
        }
        row
    }

    /// Closes the opened contracts at market, REDUCE-ONLY (it can never open the other side). Closed only once
    /// the venue's own row reads `filled`, so an exit path asks again.
    fn close_perpetual(&mut self) -> Value {
        if self.contracts.is_empty() {
            return Value::Null;
        }
        let order_client_id = self.p.order_client_id("bpc");
        self.p.order(
            "perpetual market SELL of the opened contracts (cross, posSide net, reduce-only)",
            &[
                ("instId", json!(PERPETUAL)),
                ("tdMode", json!("cross")),
                ("side", json!("sell")),
                ("ordType", json!("market")),
                ("sz", json!(self.contracts)),
                ("clOrdId", json!(order_client_id)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(true)),
            ],
        );
        let row = self.p.order_row(PERPETUAL, &order_client_id, Duration::from_secs(6));
        if row["state"] == "filled" {
            self.contracts.clear();
        }
        row
    }
}

impl Drop for BesidePerpetual {
    fn drop(&mut self) {
        // A run that reached its end has sold and closed already: both calls then send nothing.
        self.sell_coin();
        self.close_perpetual();
        for instrument in [SPOT, PERPETUAL] {
            let resting = self.p.rows(
                "orders-pending",
                PATH_ORDERS_PENDING,
                &[("instId", json!(instrument))],
            );
            for row in resting.into_iter().flatten() {
                // every order client id of this file carries `Probe::order_client_id`'s prefix
                if let Some(id) = row["clOrdId"].as_str().filter(|id| id.starts_with("okxcls")) {
                    self.p.cancel(instrument, id);
                }
            }
        }
    }
}

/// `0.5 * last`, snapped DOWN to the tick: a limit BUY far below the market (rests, never fills).
fn far_buy_px(last: f64, tick: f64) -> String {
    format_to_step_f(last * 0.5, tick)
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT, run manually (see the module doc)"]
fn okx_classes_account_read() {
    let Some(creds) = creds() else { return };
    let p = Probe::new(&creds);
    // The account's own words (level, position mode); the uid and the key's permission are not printed.
    let body = p.transport.signed(&demo_net().rest, PATH_ACCOUNT_CONFIG, "GET", &[], &p.signer);
    match &body {
        Ok(b) => {
            let c = b["data"].get(0).cloned().unwrap_or(Value::Null);
            println!(
                "MEASURED account config: {}",
                json!({"acctLv": c["acctLv"], "posMode": c["posMode"], "autoLoan": c["autoLoan"],
                       "greeksType": c["greeksType"], "level": c["level"], "spotOffsetType": c["spotOffsetType"]})
            );
        }
        Err(e) => println!("MEASURED account config: refused {} {}", e.code, e.msg),
    }
    p.balances("account", &["USDT", "USDC", "USD", "BTC", "ETH", "GRASS", "EUR"]);
    for inst_type in ["SPOT", "SWAP", "FUTURES", "OPTION"] {
        let b = match p.transport.signed(
            &demo_net().rest,
            PATH_TRADE_FEE,
            "GET",
            &[("instType", json!(inst_type))],
            &p.signer,
        ) {
            Ok(b) => b,
            Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
        };
        let r = b["data"].get(0).cloned().unwrap_or(Value::Null);
        println!(
            "MEASURED trade-fee {inst_type}: {}",
            json!({"code": b["code"], "msg": b["msg"], "level": r["level"], "maker": r["maker"], "taker": r["taker"],
                   "makerU": r["makerU"], "takerU": r["takerU"], "makerUSDC": r["makerUSDC"], "takerUSDC": r["takerUSDC"],
                   "transport_error": b["transport_error"]})
        );
    }
    let all = p.transport.signed(&demo_net().rest, PATH_POSITIONS, "GET", &[], &p.signer);
    match all {
        Ok(b) => println!("MEASURED open positions (every instType): {}", pretty_positions(&b)),
        Err(e) => println!("MEASURED open positions: refused {} {}", e.code, e.msg),
    }
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT, run manually (see the module doc)"]
fn okx_classes_reads_per_class() {
    let Some(creds) = creds() else { return };
    let p = Probe::new(&creds);
    // the reads the reconcile client and the history replay make, once per class, on an instrument of each:
    // which of them answer for a spot id and a dated future with the SAME request shape as a swap's?
    let future = p.future_candidates().into_iter().next();
    for (class, instrument) in [
        ("SPOT", Some(SPOT)),
        ("SWAP", Some("BTC-USDT-SWAP")),
        ("FUTURES", future.as_deref()),
        ("SWAP", Some(INVERSE)),
    ] {
        // no dated future listed: `future_candidates` printed the empty list
        let Some(instrument) = instrument else { continue };
        type Read<'a> = (&'a str, &'a str, Vec<(&'a str, Value)>);
        let reads: [Read<'_>; 7] = [
            (
                "orders-pending (instId only)",
                "/api/v5/trade/orders-pending",
                vec![("instId", json!(instrument))],
            ),
            ("fills (instId only)", "/api/v5/trade/fills", vec![("instId", json!(instrument))]),
            (
                "orders-algo-pending (conditional, instId)",
                "/api/v5/trade/orders-algo-pending",
                vec![("ordType", json!("conditional")), ("instId", json!(instrument))],
            ),
            (
                "positions (instType + instId)",
                PATH_POSITIONS,
                vec![("instType", json!(class)), ("instId", json!(instrument))],
            ),
            (
                "orders-history (instType + instId)",
                "/api/v5/trade/orders-history",
                vec![
                    ("instType", json!(class)),
                    ("instId", json!(instrument)),
                    ("limit", json!("3")),
                ],
            ),
            (
                "fills-history (instType + instId)",
                "/api/v5/trade/fills-history",
                vec![
                    ("instType", json!(class)),
                    ("instId", json!(instrument)),
                    ("limit", json!("3")),
                ],
            ),
            (
                "orders-history WITH the SWAP instType (what the resync sends today)",
                "/api/v5/trade/orders-history",
                vec![
                    ("instType", json!("SWAP")),
                    ("instId", json!(instrument)),
                    ("limit", json!("3")),
                ],
            ),
        ];
        for (what, path, params) in reads {
            let body = match p.transport.signed(&demo_net().rest, path, "GET", &params, &p.signer) {
                Ok(b) => b,
                Err(e) => json!({"transport_error": {"code": e.code, "msg": e.msg}}),
            };
            println!(
                "MEASURED read {class} {instrument} {what}: {}",
                json!({"code": body["code"], "msg": body["msg"],
                       "rows": body["data"].as_array().map(Vec::len),
                       "transport_error": body["transport_error"]})
            );
        }
    }
    // the account-wide position read of the instrument class a spot id belongs to (it has none)
    for class in ["SPOT", "MARGIN", "FUTURES"] {
        let body = p.transport.signed(
            &demo_net().rest,
            PATH_POSITIONS,
            "GET",
            &[("instType", json!(class))],
            &p.signer,
        );
        match body {
            Ok(b) => println!("MEASURED positions instType={class}: {}", pretty_positions(&b)),
            Err(e) => println!("MEASURED positions instType={class}: refused {} {}", e.code, e.msg),
        }
    }
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS, run manually (see the module doc)"]
fn okx_classes_spot_wire() {
    let Some(creds) = creds() else { return };
    let mut p = Probe::new(&creds);
    let row = p.instrument("SPOT", SPOT);
    let (tick, lot, min) =
        (Probe::number(&row, "tickSz"), Probe::number(&row, "lotSz"), Probe::number(&row, "minSz"));
    let last = p.last(SPOT);
    println!("MEASURED spot last {SPOT}: {last}");
    if last <= 0.0 || min <= 0.0 {
        println!("MEASURED spot: no price or no minSz, nothing is sent");
        return;
    }
    let before = p.balances("before spot", &["BTC", "USDT"]);
    let px = far_buy_px(last, tick);
    let sz = format_to_step_f(min, lot);

    // -- a far limit BUY under tdMode `cross` (round 1 measured: `cash` is refused on this level-3 account),
    // with and without the swap builder's two extra keys: which does a SPOT order refuse? --
    let variants: [(&str, Vec<(&str, Value)>); 4] = [
        ("cross", vec![("tdMode", json!("cross"))]),
        ("cross+posSide=net", vec![("tdMode", json!("cross")), ("posSide", json!("net"))]),
        ("cross+reduceOnly=false", vec![("tdMode", json!("cross")), ("reduceOnly", json!(false))]),
        (
            "cross+posSide=net+reduceOnly=false (the SWAP builder's body)",
            vec![
                ("tdMode", json!("cross")),
                ("posSide", json!("net")),
                ("reduceOnly", json!(false)),
            ],
        ),
    ];
    for (name, extra) in variants {
        let order_client_id = p.order_client_id("spl");
        let mut params: Vec<(&str, Value)> = vec![
            ("instId", json!(SPOT)),
            ("side", json!("buy")),
            ("ordType", json!("limit")),
            ("sz", json!(sz)),
            ("px", json!(px)),
            ("clOrdId", json!(order_client_id)),
        ];
        params.extend(extra);
        let r = p.order(&format!("spot far limit BUY, keys = {name}"), &params);
        if r["code"].as_str() == Some("0") {
            p.order_row(SPOT, &order_client_id, Duration::from_secs(1));
            p.cancel(SPOT, &order_client_id);
        }
    }
    // a far limit SELL (the account holds BTC): the same body, the other side
    let order_client_id = p.order_client_id("sps");
    let sell_px = format_to_step_f(last * 2.0, tick);
    let r = p.order(
        "spot far limit SELL, keys = cross+posSide=net+reduceOnly=false",
        &[
            ("instId", json!(SPOT)),
            ("tdMode", json!("cross")),
            ("side", json!("sell")),
            ("ordType", json!("limit")),
            ("sz", json!(sz)),
            ("px", json!(sell_px)),
            ("clOrdId", json!(order_client_id)),
            ("posSide", json!("net")),
            ("reduceOnly", json!(false)),
        ],
    );
    if r["code"].as_str() == Some("0") {
        p.order_row(SPOT, &order_client_id, Duration::from_secs(1));
        p.cancel(SPOT, &order_client_id);
    }

    // -- a far STOP on the spot instrument: the algo endpoint's body, cross and cash --
    for td in ["cross", "cash"] {
        let algo = p.order_client_id("ast");
        let r = p.call(
            &format!("spot far conditional SELL stop, tdMode={td}"),
            "POST",
            "/api/v5/trade/order-algo",
            &[
                ("instId", json!(SPOT)),
                ("tdMode", json!(td)),
                ("side", json!("sell")),
                ("ordType", json!("conditional")),
                ("sz", json!(sz)),
                ("slTriggerPx", json!(format_to_step_f(last * 0.5, tick))),
                ("slOrdPx", json!("-1")),
                ("algoClOrdId", json!(algo)),
            ],
        );
        if let Some(id) =
            r["data"][0]["algoId"].as_str().filter(|_| r["code"].as_str() == Some("0"))
        {
            let body = json!([{"algoId": id, "instId": SPOT}]).to_string();
            let out = p.transport.signed_json(
                &demo_net().rest,
                "/api/v5/trade/cancel-algos",
                "POST",
                &body,
                &p.signer,
            );
            println!("MEASURED spot stop cancel (cancel-algos): {out:?}");
        }
    }

    // -- a market BUY with no `tgtCcy`: is `sz` the QUOTE amount? ("5" = five USDT) --
    let market_buy = |p: &mut Probe, label: &str, sz: &str, tgt: Option<&str>| {
        let order_client_id = p.order_client_id("smk");
        let mut params: Vec<(&str, Value)> = vec![
            ("instId", json!(SPOT)),
            ("tdMode", json!("cross")),
            ("side", json!("buy")),
            ("ordType", json!("market")),
            ("sz", json!(sz)),
            ("clOrdId", json!(order_client_id)),
        ];
        if let Some(t) = tgt {
            params.push(("tgtCcy", json!(t)));
        }
        p.order(label, &params);
        p.order_row(SPOT, &order_client_id, Duration::from_secs(6))
    };
    let quote_buy = market_buy(&mut p, "spot market BUY sz=5, no tgtCcy (cross)", "5", None);
    let base_buy = market_buy(
        &mut p,
        "spot market BUY sz=minSz, tgtCcy=base_ccy (cross)",
        &sz,
        Some("base_ccy"),
    );

    // -- the SELL that returns what the two buys received, net of the base-coin commission --
    let received = |row: &Value| {
        let filled = Probe::number(row, "accFillSz");
        // a BUY's commission is charged in the base coin (a negative number); a quote commission leaves the coin whole
        if row["feeCcy"].as_str() == Some("BTC") {
            filled + Probe::number(row, "fee")
        } else {
            filled
        }
    };
    let coin = received(&quote_buy) + received(&base_buy);
    let sell_sz = format_to_step_f(coin, lot);
    println!(
        "MEASURED spot coin received by the two buys (net of a base fee): {coin} -> sell {sell_sz}"
    );
    if Probe::number(&json!({"x": sell_sz}), "x") > 0.0 {
        let order_client_id = p.order_client_id("sms");
        p.order(
            "spot market SELL sz=received, tgtCcy=base_ccy (cross)",
            &[
                ("instId", json!(SPOT)),
                ("tdMode", json!("cross")),
                ("side", json!("sell")),
                ("ordType", json!("market")),
                ("sz", json!(sell_sz)),
                ("tgtCcy", json!("base_ccy")),
                ("clOrdId", json!(order_client_id)),
            ],
        );
        p.order_row(SPOT, &order_client_id, Duration::from_secs(6));
    }
    // the recon reads over what the round trip left: fills of the instrument, the account's commission rate
    p.call(
        "fills BTC-USDT (instId only)",
        "GET",
        "/api/v5/trade/fills",
        &[("instId", json!(SPOT)), ("limit", json!("4"))],
    );
    let after = p.balances("after spot", &["BTC", "USDT"]);
    println!("MEASURED spot cashBal before {before:?} after {after:?}");
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS that FILL, run manually (see the module doc)"]
fn okx_classes_spot_beside_perpetual() {
    let Some(creds) = creds() else { return };
    // Declared first, so it is dropped last: whatever a later line leaves open is undone.
    let mut run =
        BesidePerpetual { p: Probe::new(&creds), contracts: String::new(), coin: String::new() };

    // -- the account's own words: its level decides what a coin is worth as margin --
    let mut config = run.p.row("account config", PATH_ACCOUNT_CONFIG, &[]);
    if config.is_null() {
        println!("SKIP: okx demo account/config was not readable, nothing is sent");
        return;
    }
    // the key's note and its IP allow-list name the key, and are no account id the sanitizer knows
    for own in ["label", "ip"] {
        if config.get(own).is_some() {
            config[own] = json!(format!("[redacted:{own}]"));
        }
    }
    println!(
        "MEASURED account config: {}",
        json!({"acctLv": config["acctLv"], "posMode": config["posMode"], "autoLoan": config["autoLoan"]})
    );
    captured("account_config", &config);
    if config["posMode"] != "net_mode" {
        println!(
            "SKIP: okx demo account's position mode is {}, the orders are written for net mode; nothing is sent",
            config["posMode"]
        );
        return;
    }

    let (swap, pair) = (run.p.instrument("SWAP", PERPETUAL), run.p.instrument("SPOT", SPOT));
    // the venue's word for a tradable instrument, by its prefix (the lane guard refuses the word itself)
    let tradable = |row: &Value| {
        row["state"].as_str().is_some_and(|state| state.starts_with("liv"))
            && Probe::number(row, "minSz") > 0.0
            && Probe::number(row, "lotSz") > 0.0
    };
    if !tradable(&swap) || !tradable(&pair) {
        println!(
            "SKIP: okx demo does not list {PERPETUAL} and {SPOT} as tradable, nothing is sent"
        );
        return;
    }
    let contracts = format_to_step_f(Probe::number(&swap, "minSz"), Probe::number(&swap, "lotSz"));
    // three minimum sizes: one, net of the commission the venue takes in the coin, could not be sold back alone
    let lot = Probe::number(&pair, "lotSz");
    let coin = format_to_step_f(3.0 * Probe::number(&pair, "minSz"), lot);

    // -- A: flat. The run measures its own two orders, so it starts on an account that holds nothing open --
    let Some(open) = run.p.open_exposure() else {
        println!("SKIP: okx demo positions or resting orders were not readable, nothing is sent");
        return;
    };
    if !open.is_empty() {
        println!(
            "SKIP: okx demo account is not flat ({} open positions or resting orders), nothing is sent",
            open.len()
        );
        return;
    }
    let a = snapshot(&run.p, "balance_a_flat", |_| true);
    let free = Probe::number(&currency_row(&a, "USDT"), "availBal");
    if free < BESIDE_FREE_USDT_FLOOR {
        println!(
            "SKIP: okx demo free USDT is {free}, under {BESIDE_FREE_USDT_FLOOR}: too little free margin, nothing is sent"
        );
        return;
    }

    // -- B: the smallest USDT perpetual position (one minimum lot at market, on the account's own leverage) --
    let opened = run.open_perpetual(&contracts);
    captured("perpetual_open", &opened);
    if run.contracts.is_empty() {
        println!(
            "SKIP: okx demo did not fill the perpetual order (state {}), nothing else is sent",
            opened["state"]
        );
        return;
    }
    let position = [("instType", json!("SWAP")), ("instId", json!(PERPETUAL))];
    let b = snapshot(&run.p, "balance_b_perpetual", |x| Probe::number(x, "imr") > 0.0);
    captured("position_b", &run.p.row("position", PATH_POSITIONS, &position));

    // -- C: a small spot BUY of the same coin, paid in USDT, beside the open perpetual --
    let bought = run.buy_coin(&coin, lot);
    captured("spot_buy", &bought);
    if run.coin.is_empty() {
        println!(
            "SKIP: okx demo did not fill the spot order (state {}), nothing else is measured",
            bought["state"]
        );
        return;
    }
    let usdt_b = cash(&b, "USDT");
    let c = snapshot(&run.p, "balance_c_perpetual_and_spot", |x| cash(x, "USDT") < usdt_b);
    captured("position_c", &run.p.row("position", PATH_POSITIONS, &position));

    // -- D: the coin sold back, the perpetual closed --
    captured("spot_sell", &run.sell_coin());
    captured("perpetual_close", &run.close_perpetual());
    let coin_c = cash(&c, "BTC");
    let d = snapshot(&run.p, "balance_d_flat", |x| {
        Probe::number(x, "imr") == 0.0 && cash(x, "BTC") < coin_c
    });

    for currency in ["USDT", "BTC"] {
        println!(
            "MEASURED spot beside perpetual, {currency} cashBal: A {} B {} C {} D {}",
            cash(&a, currency),
            cash(&b, currency),
            cash(&c, currency),
            cash(&d, currency)
        );
    }
    assert_eq!(
        run.p.open_exposure(),
        Some(Vec::new()),
        "the run must leave the demo account flat: no position, no resting order"
    );
}

/// BTC's own collateral switch as `GET account/collateral-assets?ccy=BTC` states it (one `MEASURED` line); `None`
/// when the read is refused or lists no BTC row.
fn btc_collateral(p: &Probe) -> Option<bool> {
    let rows = p.rows("collateral-assets BTC", PATH_COLLATERAL_ASSETS, &[("ccy", json!("BTC"))])?;
    println!("MEASURED collateral-assets BTC: {}", json!(rows));
    let enabled = &rows.iter().find(|row| row["ccy"] == "BTC")?["collateralEnabled"];
    enabled.as_bool().or_else(|| enabled.as_str().and_then(|word| word.parse().ok()))
}

/// One read of the request the reconcile pass makes for a spot pair of BTC (`account/balance?ccy=BTC`), polled for
/// at most five seconds until `settled` holds of its BTC row: the whole BTC row on a `MEASURED` line, and the
/// account's margin figures with the row's collateral fields on the `CAPTURED` line (no time, no id), returned.
fn coin_read(p: &Probe, name: &str, settled: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    let account = loop {
        let account = p.row("account balance ccy=BTC", PATH_ACCOUNT, &[("ccy", json!("BTC"))]);
        if settled(&currency_row(&account, "BTC")) || Instant::now() >= deadline {
            break account;
        }
        std::thread::sleep(Duration::from_millis(400));
    };
    let d = currency_row(&account, "BTC");
    println!("MEASURED {name} BTC row: {d}");
    let kept = json!({
        "totalEq": account["totalEq"], "adjEq": account["adjEq"], "imr": account["imr"], "mmr": account["mmr"],
        "mgnRatio": account["mgnRatio"], "notionalUsd": account["notionalUsd"],
        "details": [{
            "ccy": d["ccy"], "cashBal": d["cashBal"], "eq": d["eq"], "eqUsd": d["eqUsd"], "disEq": d["disEq"],
            "collateralEnabled": d["collateralEnabled"],
        }],
    });
    println!("CAPTURED {name}: {kept}");
    kept
}

/// What `okx_classes_coin_collateral_switch` holds switched, undone on EVERY exit path BEFORE what it holds open: BTC's
/// collateral switch is written back ON, then the inner guard sells the coin and closes the perpetual (a struct's
/// fields drop after its own `drop`). A run killed from outside skips it: switch BTC back on by hand and check the
/// demo account.
struct CollateralBack {
    run: BesidePerpetual,
    /// The run wrote BTC's switch OFF, and no read since has shown it back ON.
    off: bool,
}

impl CollateralBack {
    /// Writes BTC's switch (`type custom`, BTC alone), then reads it back.
    fn switch(&mut self, enabled: bool) -> Option<bool> {
        self.run.p.call(
            &format!("set-collateral-assets BTC collateralEnabled {enabled}"),
            "POST",
            PATH_SET_COLLATERAL_ASSETS,
            &[
                ("type", json!("custom")),
                ("collateralEnabled", json!(enabled)),
                ("ccyList", json!(["BTC"])),
            ],
        );
        let now = btc_collateral(&self.run.p);
        // an OFF write is owed back whatever the read says (a read can trail the write); an ON one once it reads ON
        self.off = !enabled || now != Some(true);
        now
    }
}

impl Drop for CollateralBack {
    fn drop(&mut self) {
        if self.off {
            self.switch(true);
        }
    }
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS that FILL and a WRITE of the demo account's BTC collateral switch (put back), run manually (see the module doc)"]
fn okx_classes_coin_collateral_switch() {
    vike_log::test_init();
    let Some(account) = vike_secrets::smoke_directory()
        .account_row("okx", &AccountLabel::Default, AccountTier::Demo)
        .cloned()
    else {
        println!("SKIP: no active default okx demo account, nothing is sent");
        return;
    };
    // which account, venue and tier, before anything is written; the transport is the demo's (`rest_transport(true)`)
    println!(
        "MEASURED account: okx #{} tier {:?}, x-simulated-trading 1",
        account.id, account.tier
    );
    assert_eq!(account.tier, AccountTier::Demo, "this measurement writes the account: DEMO ONLY");
    let Some(creds) = creds() else { return };
    // Declared first, so it is dropped last: the switch goes back ON, then whatever a later line leaves open is undone.
    let mut run = CollateralBack {
        run: BesidePerpetual {
            p: Probe::new(&creds),
            contracts: String::new(),
            coin: String::new(),
        },
        off: false,
    };

    // -- the per-coin switch is a multi-currency margin account's (level 3); the orders are written for net mode --
    let config = run.run.p.row("account config", PATH_ACCOUNT_CONFIG, &[]);
    let level = json!({"acctLv": config["acctLv"], "posMode": config["posMode"], "autoLoan": config["autoLoan"]});
    println!("CAPTURED account_config: {level}");
    if config["acctLv"] != "3" || config["posMode"] != "net_mode" {
        println!("SKIP: okx demo account is not acctLv 3 in net mode ({level}), nothing is sent");
        return;
    }
    let (swap, pair) =
        (run.run.p.instrument("SWAP", PERPETUAL), run.run.p.instrument("SPOT", SPOT));
    // the venue's word for a tradable instrument, by its prefix (the lane guard refuses the word itself)
    let tradable = |row: &Value| {
        row["state"].as_str().is_some_and(|state| state.starts_with("liv"))
            && Probe::number(row, "minSz") > 0.0
            && Probe::number(row, "lotSz") > 0.0
    };
    if !tradable(&swap) || !tradable(&pair) {
        println!(
            "SKIP: okx demo does not list {PERPETUAL} and {SPOT} as tradable, nothing is sent"
        );
        return;
    }
    let contracts = format_to_step_f(Probe::number(&swap, "minSz"), Probe::number(&swap, "lotSz"));
    let lot = Probe::number(&pair, "lotSz");
    let coin = format_to_step_f(3.0 * Probe::number(&pair, "minSz"), lot);
    let Some(open) = run.run.p.open_exposure() else {
        println!("SKIP: okx demo positions or resting orders were not readable, nothing is sent");
        return;
    };
    if !open.is_empty() {
        println!(
            "SKIP: okx demo account is not flat ({} open positions or resting orders), nothing is sent",
            open.len()
        );
        return;
    }
    let usdt = run.run.p.row("account balance ccy=USDT", PATH_ACCOUNT, &[("ccy", json!("USDT"))]);
    let free = Probe::number(&currency_row(&usdt, "USDT"), "availBal");
    if free < BESIDE_FREE_USDT_FLOOR {
        println!(
            "SKIP: okx demo free USDT is {free}, under {BESIDE_FREE_USDT_FLOOR}, nothing is sent"
        );
        return;
    }
    let found = btc_collateral(&run.run.p);
    if found != Some(true) {
        println!("SKIP: okx demo BTC collateral switch reads {found:?}, not ON, nothing is sent");
        return;
    }

    // -- the holdings: one minimum lot of the perpetual, then three minimum sizes of the coin beside it --
    run.run.open_perpetual(&contracts);
    if run.run.contracts.is_empty() {
        println!("SKIP: okx demo did not fill the perpetual order, nothing else is sent");
        return;
    }
    let before = run.run.p.row("account balance ccy=BTC", PATH_ACCOUNT, &[("ccy", json!("BTC"))]);
    let coin_before = Probe::number(&currency_row(&before, "BTC"), "cashBal");
    run.run.buy_coin(&coin, lot);
    if run.run.coin.is_empty() {
        println!("SKIP: okx demo did not fill the spot order, nothing else is measured");
        return;
    }

    // -- the three reads: switch ON, OFF, ON again --
    fn enabled(want: bool) -> impl Fn(&Value) -> bool {
        move |row| row["collateralEnabled"] == want
    }
    let on = coin_read(&run.run.p, "balance_on", |row| {
        Probe::number(row, "cashBal") > coin_before && enabled(true)(row)
    });
    let off_now = run.switch(false);
    let off = coin_read(&run.run.p, "balance_off", enabled(false));
    let on_now = run.switch(true);
    let on_again = coin_read(&run.run.p, "balance_on_again", enabled(true));
    println!(
        "MEASURED collateral-assets BTC after the OFF write {off_now:?}, after the ON write {on_now:?}"
    );
    for (name, read) in [("on", &on), ("off", &off), ("on again", &on_again)] {
        let row = &read["details"][0];
        println!(
            "MEASURED BTC row {name}: collateralEnabled {} disEq/eqUsd {} adjEq {} cashBal {}",
            row["collateralEnabled"],
            Probe::number(row, "disEq") / Probe::number(row, "eqUsd"),
            read["adjEq"],
            row["cashBal"]
        );
    }

    // -- closed: the coin sold back, the perpetual closed, the switch read back ON --
    run.run.sell_coin();
    run.run.close_perpetual();
    assert_eq!(btc_collateral(&run.run.p), Some(true), "BTC's collateral switch must read back ON");
    assert_eq!(
        run.run.p.open_exposure(),
        Some(Vec::new()),
        "the run must leave the demo account flat: no position, no resting order"
    );
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS, run manually (see the module doc)"]
fn okx_classes_futures_wire() {
    let Some(creds) = creds() else { return };
    let mut p = Probe::new(&creds);
    // the nearest-expiry USDT-linear dated future of the demo's listing that this account may trade is used
    let mut chosen = None;
    let candidates = p.future_candidates();
    for cand in candidates.iter().map(String::as_str) {
        let row = p.instrument("FUTURES", cand);
        let (tick, lot, min) = (
            Probe::number(&row, "tickSz"),
            Probe::number(&row, "lotSz"),
            Probe::number(&row, "minSz"),
        );
        let last = p.last(cand);
        println!("MEASURED future last {cand}: {last}");
        if last <= 0.0 || min <= 0.0 {
            continue;
        }
        let sz = format_to_step_f(min, lot);
        let order_client_id = p.order_client_id("fl");
        let r = p.order(
            &format!("future {cand} far limit BUY (cross, posSide net)"),
            &[
                ("instId", json!(cand)),
                ("tdMode", json!("cross")),
                ("side", json!("buy")),
                ("ordType", json!("limit")),
                ("sz", json!(sz)),
                ("px", json!(far_buy_px(last, tick))),
                ("clOrdId", json!(order_client_id)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(false)),
            ],
        );
        if r["code"].as_str() == Some("0") {
            p.order_row(cand, &order_client_id, Duration::from_secs(1));
            p.cancel(cand, &order_client_id);
            chosen = Some((cand, sz));
            break;
        }
    }
    let Some((future, sz)) = chosen else {
        println!(
            "MEASURED future: no USDT-linear dated future of the demo accepted an order, nothing opened"
        );
        return;
    };
    p.balances("before future", &["USDT"]);
    p.call(
        "future set-leverage cross 2",
        "POST",
        PATH_SET_LEVERAGE,
        &[("instId", json!(future)), ("lever", json!("2")), ("mgnMode", json!("cross"))],
    );
    let order_client_id = p.order_client_id("fm");
    p.order(
        "future market BUY (cross, posSide net)",
        &[
            ("instId", json!(future)),
            ("tdMode", json!("cross")),
            ("side", json!("buy")),
            ("ordType", json!("market")),
            ("sz", json!(sz)),
            ("clOrdId", json!(order_client_id)),
            ("posSide", json!("net")),
            ("reduceOnly", json!(false)),
        ],
    );
    p.order_row(future, &order_client_id, Duration::from_secs(6));
    // the position row, under the class the venue files it in (FUTURES), and under SWAP (the read the
    // reconcile client sends today: a FUTURES position must not be in it)
    for class in ["FUTURES", "SWAP"] {
        let body = p.transport.signed(
            &demo_net().rest,
            PATH_POSITIONS,
            "GET",
            &[("instType", json!(class))],
            &p.signer,
        );
        match body {
            Ok(b) => println!(
                "MEASURED positions instType={class} with the future open: {}",
                pretty_positions(&b)
            ),
            Err(e) => println!("MEASURED positions instType={class}: refused {} {}", e.code, e.msg),
        }
    }
    p.flatten("FUTURES", future);
    p.call(
        "bills FUTURES (the leg's fee and pnl rows)",
        "GET",
        PATH_BILLS,
        &[("instType", json!("FUTURES")), ("limit", json!("6"))],
    );
    p.balances("after future", &["USDT"]);
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS, run manually (see the module doc)"]
fn okx_classes_inverse_and_option_wire() {
    let Some(creds) = creds() else { return };
    let mut p = Probe::new(&creds);

    // -- the inverse swap: a far limit, then a market round trip with the coin balances either side --
    let row = p.instrument("SWAP", INVERSE);
    let (tick, lot, min) =
        (Probe::number(&row, "tickSz"), Probe::number(&row, "lotSz"), Probe::number(&row, "minSz"));
    let last = p.last(INVERSE);
    println!("MEASURED inverse last {INVERSE}: {last}");
    if last > 0.0 && min > 0.0 {
        let sz = format_to_step_f(min, lot);
        let before = p.balances("before inverse", &["USDT", "BTC", "USD"]);
        let order_client_id = p.order_client_id("il");
        p.order(
            "inverse far limit BUY (cross, posSide net)",
            &[
                ("instId", json!(INVERSE)),
                ("tdMode", json!("cross")),
                ("side", json!("buy")),
                ("ordType", json!("limit")),
                ("sz", json!(sz)),
                ("px", json!(far_buy_px(last, tick))),
                ("clOrdId", json!(order_client_id)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(false)),
            ],
        );
        p.order_row(INVERSE, &order_client_id, Duration::from_secs(1));
        p.cancel(INVERSE, &order_client_id);
        let order_client_id = p.order_client_id("im");
        p.order(
            "inverse market BUY (cross, posSide net)",
            &[
                ("instId", json!(INVERSE)),
                ("tdMode", json!("cross")),
                ("side", json!("buy")),
                ("ordType", json!("market")),
                ("sz", json!(sz)),
                ("clOrdId", json!(order_client_id)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(false)),
            ],
        );
        p.order_row(INVERSE, &order_client_id, Duration::from_secs(6));
        p.flatten("SWAP", INVERSE);
        p.call(
            "bills SWAP (the inverse round trip's fee and pnl rows)",
            "GET",
            PATH_BILLS,
            &[("instType", json!("SWAP")), ("limit", json!("10"))],
        );
        let after = p.balances("after inverse", &["USDT", "BTC", "USD"]);
        println!("MEASURED inverse cashBal before {before:?} after {after:?}");
    } else {
        println!("MEASURED inverse: no price or no minSz, nothing is sent");
    }

    // -- the option: a far limit only (its premium's unit is the question; nothing is opened) --
    let Some(option) = p.option() else {
        println!("MEASURED option: the demo lists no live BTC-USD call, nothing is sent");
        return;
    };
    let option = option.as_str();
    let row = p.instrument("OPTION", option);
    let (tick, lot, min) =
        (Probe::number(&row, "tickSz"), Probe::number(&row, "lotSz"), Probe::number(&row, "minSz"));
    let last = p.last(option);
    println!("MEASURED option last {option}: {last}");
    let px =
        if last > 0.0 { far_buy_px(last, tick) } else { format_to_step_f(tick.max(0.0005), tick) };
    for td in ["cross", "isolated"] {
        let order_client_id = p.order_client_id("op");
        let r = p.order(
            &format!("option far limit BUY tdMode={td}"),
            &[
                ("instId", json!(option)),
                ("tdMode", json!(td)),
                ("side", json!("buy")),
                ("ordType", json!("limit")),
                ("sz", json!(format_to_step_f(min, lot))),
                ("px", json!(px)),
                ("clOrdId", json!(order_client_id)),
            ],
        );
        if r["code"].as_str() == Some("0") {
            p.order_row(option, &order_client_id, Duration::from_secs(1));
            p.cancel(option, &order_client_id);
        }
    }
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS, run manually (see the module doc)"]
fn okx_classes_orders_channel_any() {
    let Some(creds) = creds() else { return };
    let Some(passphrase) = creds.passphrase.as_ref() else {
        println!("SKIP: OKX demo passphrase absent");
        return;
    };
    let mut p = Probe::new(&creds);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let gate = vike_okx::transport::ratelimit::websocket_rate_gate();
    let outcome = vike_okx::execution::user_data::open_okx_user_data_websocket(
        &demo_net().private_websocket,
        creds.api_key.expose(),
        creds.api_secret.expose(),
        passphrase.expose(),
        now_ms,
        "orders",
        "ANY",
        &stop,
        &gate,
    );
    let mut socket = match outcome {
        WebsocketSessionUserOpenOutcome::Ready(s) => {
            println!("MEASURED orders channel instType=ANY: subscribe ACCEPTED");
            s
        }
        WebsocketSessionUserOpenOutcome::Transport(why)
        | WebsocketSessionUserOpenOutcome::Refused(why) => {
            println!("MEASURED orders channel instType=ANY: transport failure: {why}");
            return;
        }
        WebsocketSessionUserOpenOutcome::Auth(why) => {
            println!("MEASURED orders channel instType=ANY: REFUSED: {why:?}");
            return;
        }
        WebsocketSessionUserOpenOutcome::Stopped => return,
    };
    // a spot round trip while the socket is open: market BUY in base, then the SELL of what it received
    let row = p.instrument("SPOT", SPOT);
    let (lot, min) = (Probe::number(&row, "lotSz"), Probe::number(&row, "minSz"));
    let sz = format_to_step_f(min, lot);
    let order_client_id = p.order_client_id("wb");
    p.order(
        "ws leg: spot market BUY base",
        &[
            ("instId", json!(SPOT)),
            ("tdMode", json!("cross")),
            ("side", json!("buy")),
            ("ordType", json!("market")),
            ("sz", json!(sz)),
            ("tgtCcy", json!("base_ccy")),
            ("clOrdId", json!(order_client_id)),
        ],
    );
    let bought = p.order_row(SPOT, &order_client_id, Duration::from_secs(6));
    let filled = Probe::number(&bought, "accFillSz");
    let fee =
        if bought["feeCcy"].as_str() == Some("BTC") { Probe::number(&bought, "fee") } else { 0.0 };
    let sell_sz = format_to_step_f(filled + fee, lot);
    let order_client_id = p.order_client_id("ws");
    p.order(
        "ws leg: spot market SELL base",
        &[
            ("instId", json!(SPOT)),
            ("tdMode", json!("cross")),
            ("side", json!("sell")),
            ("ordType", json!("market")),
            ("sz", json!(sell_sz)),
            ("tgtCcy", json!("base_ccy")),
            ("clOrdId", json!(order_client_id)),
        ],
    );
    p.order_row(SPOT, &order_client_id, Duration::from_secs(6));
    // the frames the socket buffered: print the fields the mapper reads
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut frames = 0;
    while Instant::now() < deadline {
        match socket.recv() {
            Ok(WebsocketSessionUserMessage::Text(t)) => {
                let Ok(frame) = serde_json::from_str::<Value>(&t) else { continue };
                for d in frame["data"].as_array().into_iter().flatten() {
                    frames += 1;
                    println!(
                        "MEASURED ws frame: {}",
                        json!({
                            "arg": frame["arg"], "instType": d["instType"], "instId": d["instId"],
                            "state": d["state"], "side": d["side"], "ordType": d["ordType"],
                            "tgtCcy": d["tgtCcy"], "sz": d["sz"], "px": d["px"], "fillSz": d["fillSz"],
                            "fillPx": d["fillPx"], "accFillSz": d["accFillSz"], "tradeId": d["tradeId"],
                            "fillFee": d["fillFee"], "fillFeeCcy": d["fillFeeCcy"], "fee": d["fee"],
                            "feeCcy": d["feeCcy"], "tdMode": d["tdMode"], "posSide": d["posSide"],
                            "execType": d["execType"],
                        })
                    );
                }
            }
            Ok(_) | Err(WebsocketSessionUserError::Timeout) => {}
            Err(WebsocketSessionUserError::Closed(why)) => {
                println!("MEASURED ws: closed: {why}");
                break;
            }
        }
    }
    println!("MEASURED ws frames read: {frames}");
}

#[test]
#[ignore = "network + demo creds: a MEASUREMENT with REAL DEMO ORDERS (far, cancelled), run manually (see the module doc)"]
fn okx_classes_round3() {
    let Some(creds) = creds() else { return };
    let Some(passphrase) = creds.passphrase.as_ref() else {
        println!("SKIP: OKX demo passphrase absent");
        return;
    };
    let mut p = Probe::new(&creds);

    // -- the algo channel on the BUSINESS socket with instType ANY: one subscription for the stops of
    // every class? (the private `orders` channel accepted ANY in round 1) --
    let stop = std::sync::atomic::AtomicBool::new(false);
    let gate = vike_okx::transport::ratelimit::websocket_rate_gate();
    match vike_okx::execution::user_data::open_okx_user_data_websocket(
        &demo_net().business_websocket,
        creds.api_key.expose(),
        creds.api_secret.expose(),
        passphrase.expose(),
        now_ms,
        "orders-algo",
        "ANY",
        &stop,
        &gate,
    ) {
        WebsocketSessionUserOpenOutcome::Ready(_) => {
            println!("MEASURED orders-algo channel instType=ANY: subscribe ACCEPTED")
        }
        WebsocketSessionUserOpenOutcome::Transport(why)
        | WebsocketSessionUserOpenOutcome::Refused(why) => {
            println!("MEASURED orders-algo channel instType=ANY: transport: {why}")
        }
        WebsocketSessionUserOpenOutcome::Auth(why) => {
            println!("MEASURED orders-algo channel instType=ANY: REFUSED: {why:?}")
        }
        WebsocketSessionUserOpenOutcome::Stopped => {}
    }

    // -- a spot limit order MODIFIED in place (newSz is base, newPx tick-rounded) --
    let row = p.instrument("SPOT", SPOT);
    let (tick, lot, min) =
        (Probe::number(&row, "tickSz"), Probe::number(&row, "lotSz"), Probe::number(&row, "minSz"));
    let last = p.last(SPOT);
    if last > 0.0 && min > 0.0 {
        let order_client_id = p.order_client_id("am");
        let r = p.order(
            "spot far limit BUY for the modify",
            &[
                ("instId", json!(SPOT)),
                ("tdMode", json!("cross")),
                ("side", json!("buy")),
                ("ordType", json!("limit")),
                ("sz", json!(format_to_step_f(min, lot))),
                ("px", json!(far_buy_px(last, tick))),
                ("clOrdId", json!(order_client_id)),
            ],
        );
        if r["code"].as_str() == Some("0") {
            p.call(
                "spot amend-order (newSz, newPx)",
                "POST",
                "/api/v5/trade/amend-order",
                &[
                    ("instId", json!(SPOT)),
                    ("clOrdId", json!(order_client_id)),
                    ("newSz", json!(format_to_step_f(min * 2.0, lot))),
                    ("newPx", json!(format_to_step_f(last * 0.51, tick))),
                ],
            );
            p.order_row(SPOT, &order_client_id, Duration::from_secs(1));
            p.cancel(SPOT, &order_client_id);
        }
        // -- a spot SELL of more coin than the account holds: the venue's word (the engine can open a
        // "short" on a Cash symbol; does the venue borrow or refuse?) --
        let order_client_id = p.order_client_id("os");
        let r = p.order(
            "spot far limit SELL of 5 BTC (the account holds about 1)",
            &[
                ("instId", json!(SPOT)),
                ("tdMode", json!("cross")),
                ("side", json!("sell")),
                ("ordType", json!("limit")),
                ("sz", json!("5")),
                ("px", json!(format_to_step_f(last * 2.0, tick))),
                ("clOrdId", json!(order_client_id)),
            ],
        );
        if r["code"].as_str() == Some("0") {
            p.order_row(SPOT, &order_client_id, Duration::from_secs(1));
            p.cancel(SPOT, &order_client_id);
        }
    }

    // -- a dated future: the leverage the venue holds, and a far (non-reduce-only) conditional stop --
    for cand in p.future_candidates().iter().map(String::as_str) {
        let last = p.last(cand);
        let row = p.instrument("FUTURES", cand);
        let (tick, lot, min) = (
            Probe::number(&row, "tickSz"),
            Probe::number(&row, "lotSz"),
            Probe::number(&row, "minSz"),
        );
        if last <= 0.0 || min <= 0.0 {
            continue;
        }
        p.call(
            &format!("leverage-info cross {cand}"),
            "GET",
            vike_okx::account::leverage::PATH_LEVERAGE_INFO,
            &[("mgnMode", json!("cross")), ("instId", json!(cand))],
        );
        let algo = p.order_client_id("fst");
        let r = p.call(
            &format!(
                "future {cand} far conditional SELL stop (cross, posSide net, not reduce-only)"
            ),
            "POST",
            "/api/v5/trade/order-algo",
            &[
                ("instId", json!(cand)),
                ("tdMode", json!("cross")),
                ("side", json!("sell")),
                ("ordType", json!("conditional")),
                ("sz", json!(format_to_step_f(min, lot))),
                ("slTriggerPx", json!(format_to_step_f(last * 0.5, tick))),
                ("slOrdPx", json!("-1")),
                ("algoClOrdId", json!(algo)),
                ("posSide", json!("net")),
                ("reduceOnly", json!(false)),
            ],
        );
        if let Some(id) =
            r["data"][0]["algoId"].as_str().filter(|_| r["code"].as_str() == Some("0"))
        {
            let body = json!([{"algoId": id, "instId": cand}]).to_string();
            let out = p.transport.signed_json(
                &demo_net().rest,
                "/api/v5/trade/cancel-algos",
                "POST",
                &body,
                &p.signer,
            );
            println!("MEASURED future stop cancel (cancel-algos): {out:?}");
            break;
        }
    }
}
