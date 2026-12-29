//! LIVE demo probe for the Bybit instrument CLASSES the exec plane did not trade (decision 0231): the
//! wire facts that the offline fixtures under `tests/fixtures/classes/` were captured from.
//!
//!     VIKE_SETTINGS_DIR=<settings> VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-bybit --test bybit_smokes -- --ignored --nocapture --test-threads=1 bybit_classes_probe::
//!
//! `#[ignore]`d and DEMO ACCOUNT ONLY (the default demo row's keys, the release seed's demo host; it self-skips without them).
//! It MUTATES the demo account for seconds and leaves it flat: per class it (1) reads the instrument row,
//! (2) rests ONE far limit order under its own `bbcls` order-link id, reads the venue's own echo of it
//! (`order/realtime`), cancels it by id and reads the closed row (`order/history`), (3) for a class whose
//! ordinary order can be placed at minimum size, round-trips the minimum (a market buy and a reduce-only
//! sell, or for spot a sell of what the buy really delivered) and prints the `execution/list` rows, the
//! `position/list` row and the wallet delta. It NEVER calls `cancel-all` (the node's own resting orders are
//! on this account), never touches a symbol the node mounts, and prints every request and its whole answer
//! as `CAPTURE <tag> <path> <params> => <envelope>` lines so the transcript IS the fixture source.
//!
//! The classes: SPOT (`category=spot`), a dated LINEAR future (`LinearFutures`, `category=linear`), the
//! INVERSE perpetual and a dated INVERSE future (`category=inverse`), an OPTION (`category=option`). An
//! answer that says the demo account cannot trade a class is a measurement too (printed, not an error).
//!
//! `classes_coin_collateral_switch` (the spec "a spot coin the venue does not take as collateral", section 2) places
//! nothing: it reads the BTC row of `wallet-balance` (`UNIFIED`, `coin=BTC`, the request the reconcile pass makes for
//! a spot pair of BTC) with BTC's own collateral switch as it finds it, writes the switch the other way
//! (`set-collateral-switch`), reads, writes it back and reads again. It writes nothing while BTC backs anything (an
//! inverse position or resting order settled in BTC, a BTC borrow) or while the account's margin balance without BTC
//! is under ten times its margin, and a `Drop` guard writes the switch back on every exit path. Its `CAPTURED` lines
//! keep the account's margin figures and the BTC row's balance and collateral fields only; they are
//! `tests/fixtures/classes/wallet_balance_btc_collateral_switch_2026-12-28.json`, which `tests/offline/classes.rs`
//! reads.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::demo_label::demo_label;
use vike_bridge_core::format::format_to_step_f;
use vike_bridge_core::json::json_number;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_bybit::execution::rest::seed_endpoints;
use vike_bybit::signer::BybitV5Signer;
use vike_bybit::transport::client::rest_transport;
use vike_model::AccountTier;
use vike_model::now_ms;
use vike_secrets::credentials::api_credentials;

/// Symbols the probe trades. None is the symbol a demo node mounts (`BTCUSDT`) or admitted in a drill
/// (`ETHUSDT`, `XRPUSDT`): a fill here reaches the node's account-wide user-data stream, which carries no
/// category on the symbol it folds.
const SPOT: &str = "DOGEUSDT";
const INVERSE_PERP: &str = "BTCUSD";
/// The inverse contracts' settlement coin (the one the demo account's collateral switch must have on).
const INVERSE_COIN: &str = "BTC";
const DATED_LINEAR_BASE: &str = "ETHUSDT-";
const INVERSE_DATED_BASE: &str = "BTCUSD";

struct Probe {
    signer: BybitV5Signer,
    transport: RestTransportJsonUreq,
    /// Orders this probe rested and has not cancelled: (category, symbol, orderLinkId). A `Drop` cancels them.
    open: std::cell::RefCell<Vec<(String, String, String)>>,
}

impl Probe {
    /// One signed call; prints the request and the WHOLE envelope. A transport failure prints and is `None`.
    fn raw(&self, tag: &str, path: &str, method: &str, params: &[(&str, Value)]) -> Option<Value> {
        let shown: serde_json::Map<String, Value> =
            params.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        let demo = seed_endpoints(AccountTier::Demo).rest;
        match self.transport.signed(&demo, path, method, params, &self.signer) {
            Ok(env) => {
                println!("CAPTURE {tag} {method} {path} {} => {env}", Value::Object(shown));
                Some(env)
            }
            Err(e) => {
                println!(
                    "CAPTURE {tag} {method} {path} {} => TRANSPORT-ERROR code={} msg={}",
                    Value::Object(shown),
                    e.code,
                    e.msg
                );
                None
            }
        }
    }

    fn ok(env: &Option<Value>) -> bool {
        env.as_ref().and_then(|e| e.get("retCode")).and_then(Value::as_i64) == Some(0)
    }

    fn result(env: &Option<Value>) -> Value {
        env.as_ref().and_then(|e| e.get("result")).cloned().unwrap_or(Value::Null)
    }

    fn first_row(env: &Option<Value>) -> Option<Value> {
        Self::result(env).get("list").and_then(Value::as_array).and_then(|l| l.first()).cloned()
    }

    /// The instrument row of `symbol` in `category` (public data through the signed client).
    fn instrument(&self, category: &str, symbol: &str) -> Option<Value> {
        let env = self.raw(
            &format!("instrument-{category}-{symbol}"),
            "/v5/market/instruments-info",
            "GET",
            &[("category", json!(category)), ("symbol", json!(symbol))],
        );
        Self::first_row(&env)
    }

    fn number(row: &Value, a: &str, b: &str) -> f64 {
        row.get(a).and_then(|x| x.get(b)).and_then(json_number).unwrap_or(0.0)
    }

    /// The mark (derivatives) or last (spot) price.
    fn price(&self, category: &str, symbol: &str) -> f64 {
        let env = self.raw(
            &format!("ticker-{category}-{symbol}"),
            "/v5/market/tickers",
            "GET",
            &[("category", json!(category)), ("symbol", json!(symbol))],
        );
        let row = Self::first_row(&env).unwrap_or(Value::Null);
        let mark = row.get("markPrice").and_then(json_number).unwrap_or(0.0);
        if mark > 0.0 { mark } else { row.get("lastPrice").and_then(json_number).unwrap_or(0.0) }
    }

    /// A fresh order-link id (36 characters at most on this venue): `bbcls-<n>-<ms>`; the tag lives in the log.
    fn link(_tag: &str) -> String {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("bbcls-{n}-{}", now_ms() % 1_000_000_000)
    }

    /// Rest `params` (a create body without the category/symbol/link) and remember it for the cleanup.
    fn rest_order(
        &self,
        tag: &str,
        category: &str,
        symbol: &str,
        extra: Vec<(&str, Value)>,
    ) -> Option<String> {
        let link = Self::link(tag);
        let mut params: Vec<(&str, Value)> = vec![
            ("category", json!(category)),
            ("symbol", json!(symbol)),
            ("orderLinkId", json!(link)),
        ];
        params.extend(extra);
        let env = self.raw(&format!("create-{tag}"), "/v5/order/create", "POST", &params);
        if !Self::ok(&env) {
            return None;
        }
        self.open.borrow_mut().push((category.to_string(), symbol.to_string(), link.clone()));
        Some(link)
    }

    fn echo_and_cancel(&self, tag: &str, category: &str, symbol: &str, link: &str) {
        let q = [
            ("category", json!(category)),
            ("symbol", json!(symbol)),
            ("orderLinkId", json!(link)),
        ];
        self.raw(&format!("realtime-{tag}"), "/v5/order/realtime", "GET", &q);
        self.raw(&format!("cancel-{tag}"), "/v5/order/cancel", "POST", &q);
        std::thread::sleep(Duration::from_millis(800));
        self.raw(&format!("history-{tag}"), "/v5/order/history", "GET", &q);
        self.open.borrow_mut().retain(|(_, _, l)| l != link);
    }

    fn account(&self, tag: &str) {
        self.raw(&format!("account-info-{tag}"), "/v5/account/info", "GET", &[]);
        self.raw(
            &format!("wallet-{tag}"),
            "/v5/account/wallet-balance",
            "GET",
            &[("accountType", json!("UNIFIED"))],
        );
    }

    fn wallet_coin(&self, coin: &str) -> f64 {
        let env = self.raw(
            &format!("wallet-coin-{coin}"),
            "/v5/account/wallet-balance",
            "GET",
            &[("accountType", json!("UNIFIED")), ("coin", json!(coin))],
        );
        Self::result(&env)
            .get("list")
            .and_then(Value::as_array)
            .and_then(|l| l.first())
            .and_then(|a| a.get("coin"))
            .and_then(Value::as_array)
            .and_then(|c| c.iter().find(|x| x.get("coin").and_then(Value::as_str) == Some(coin)))
            .and_then(|c| c.get("walletBalance"))
            .and_then(json_number)
            .unwrap_or(0.0)
    }

    fn executions(&self, tag: &str, category: &str, symbol: &str) {
        std::thread::sleep(Duration::from_millis(1500));
        self.raw(
            &format!("executions-{tag}"),
            "/v5/execution/list",
            "GET",
            &[("category", json!(category)), ("symbol", json!(symbol)), ("limit", json!(10))],
        );
    }

    fn position(&self, tag: &str, category: &str, symbol: &str) -> Option<Value> {
        let env = self.raw(
            &format!("position-{tag}"),
            "/v5/position/list",
            "GET",
            &[("category", json!(category)), ("symbol", json!(symbol))],
        );
        Self::first_row(&env)
    }

    /// Best-effort cancel of whatever this probe still rests.
    fn sweep(&self) {
        let open: Vec<_> = self.open.borrow().clone();
        for (category, symbol, link) in open {
            self.raw(
                "sweep-cancel",
                "/v5/order/cancel",
                "POST",
                &[
                    ("category", json!(category)),
                    ("symbol", json!(symbol)),
                    ("orderLinkId", json!(link)),
                ],
            );
        }
        self.open.borrow_mut().clear();
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.sweep();
    }
}

/// The qty that is worth at least `usd` at `price` on the instrument's lot grid (rounded UP one step).
fn qty_worth(usd: f64, price: f64, min_qty: f64, step: f64) -> f64 {
    let raw = (usd / price).max(min_qty);
    (raw / step).ceil() * step
}

fn probe() -> Option<Probe> {
    vike_log::test_init();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("bybit", &demo_label(&directory), AccountTier::Demo);
    let Some(creds) = api_credentials(&account, "bybit") else {
        tracing::warn!(target: "vike_bybit", "SKIP: the default bybit DEMO credentials are absent");
        return None;
    };
    Some(Probe {
        signer: BybitV5Signer::new(&creds, now_ms),
        transport: rest_transport(),
        open: std::cell::RefCell::new(Vec::new()),
    })
}

#[test]
#[ignore = "network + demo creds, mutates the demo account for seconds (see module doc)"]
fn classes_account_and_spot() {
    let Some(p) = probe() else { return };
    p.account("start");
    let Some(row) = p.instrument("spot", SPOT) else { panic!("{SPOT} is not a spot row") };
    let tick = Probe::number(&row, "priceFilter", "tickSize");
    let base_precision = Probe::number(&row, "lotSizeFilter", "basePrecision");
    let min_amount = Probe::number(&row, "lotSizeFilter", "minOrderAmt");
    let last = p.price("spot", SPOT);
    assert!(last > 0.0 && tick > 0.0 && base_precision > 0.0, "spot row: {row}");

    // (1) a far limit BUY: the echo, the cancel, the closed row.
    let far = format_to_step_f(last * 0.7, tick);
    let far_price: f64 = far.parse().unwrap();
    let qty = qty_worth(min_amount * 2.5, far_price, 0.0, base_precision);
    let link = p.rest_order(
        "spot-far",
        "spot",
        SPOT,
        vec![
            ("side", json!("Buy")),
            ("orderType", json!("Limit")),
            ("qty", json!(format_to_step_f(qty, base_precision))),
            ("price", json!(far)),
            ("timeInForce", json!("GTC")),
        ],
    );
    if let Some(link) = link {
        p.echo_and_cancel("spot-far", "spot", SPOT, &link);
    }

    // (2) a far limit SELL of coin the account may not hold: the venue's answer is the measurement.
    let sell_far = format_to_step_f(last * 1.5, tick);
    let link = p.rest_order(
        "spot-far-sell",
        "spot",
        SPOT,
        vec![
            ("side", json!("Sell")),
            ("orderType", json!("Limit")),
            ("qty", json!(format_to_step_f(qty, base_precision))),
            ("price", json!(sell_far)),
            ("timeInForce", json!("GTC")),
        ],
    );
    if let Some(link) = link {
        p.echo_and_cancel("spot-far-sell", "spot", SPOT, &link);
    }

    // (3) a MARKET BUY with `qty` and NO `marketUnit`: which unit does the venue read? Then the base-unit one.
    let base0 = p.wallet_coin("DOGE");
    let quote_qty = format!("{}", (min_amount * 2.5).ceil());
    let link = p.rest_order(
        "spot-mkt-default",
        "spot",
        SPOT,
        vec![("side", json!("Buy")), ("orderType", json!("Market")), ("qty", json!(quote_qty))],
    );
    if let Some(link) = link {
        p.executions("spot-mkt-default", "spot", SPOT);
        p.echo_and_cancel("spot-mkt-default", "spot", SPOT, &link);
    }
    let base1 = p.wallet_coin("DOGE");
    let base_quantity = qty_worth(min_amount * 2.5, last, 0.0, base_precision);
    let link = p.rest_order(
        "spot-mkt-base",
        "spot",
        SPOT,
        vec![
            ("side", json!("Buy")),
            ("orderType", json!("Market")),
            ("qty", json!(format_to_step_f(base_quantity, base_precision))),
            ("marketUnit", json!("baseCoin")),
        ],
    );
    if let Some(link) = link {
        p.executions("spot-mkt-base", "spot", SPOT);
        p.echo_and_cancel("spot-mkt-base", "spot", SPOT, &link);
    }
    let base2 = p.wallet_coin("DOGE");
    println!(
        "MEASURE spot DOGE wallet: before={base0} after-default-unit-buy={base1} after-base-unit-buy={base2}"
    );

    // (4) sell back what the account holds above its start, in BASE units, reduce-only is not a spot word.
    let held = (base2 - base0).max(0.0);
    let sell_qty = (held / base_precision).floor() * base_precision;
    if sell_qty > 0.0 {
        let link = p.rest_order(
            "spot-mkt-sell",
            "spot",
            SPOT,
            vec![
                ("side", json!("Sell")),
                ("orderType", json!("Market")),
                ("qty", json!(format_to_step_f(sell_qty, base_precision))),
                ("marketUnit", json!("baseCoin")),
            ],
        );
        if let Some(link) = link {
            p.executions("spot-mkt-sell", "spot", SPOT);
            p.echo_and_cancel("spot-mkt-sell", "spot", SPOT, &link);
        }
    }
    let base3 = p.wallet_coin("DOGE");
    println!("MEASURE spot DOGE wallet after the sell: {base3} (dust left: {})", base3 - base0);
    p.raw(
        "spot-open-orders-after",
        "/v5/order/realtime",
        "GET",
        &[("category", json!("spot")), ("symbol", json!(SPOT)), ("openOnly", json!(0))],
    );
}

/// The listed row of the first symbol in `category` whose name starts with `prefix` and satisfies `pick`.
fn listed(
    p: &Probe,
    category: &str,
    prefix: &str,
    pick: impl Fn(&Value) -> bool,
) -> Option<(String, Value)> {
    let env = p.raw(
        &format!("list-{category}-{prefix}"),
        "/v5/market/instruments-info",
        "GET",
        &[("category", json!(category)), ("limit", json!(1000))],
    );
    let list =
        Probe::result(&env).get("list").and_then(Value::as_array).cloned().unwrap_or_default();
    list.into_iter()
        .filter(|r| {
            r.get("symbol").and_then(Value::as_str).is_some_and(|s| s.starts_with(prefix))
                && r.get("status").and_then(Value::as_str) == Some("Trading")
                && pick(r)
        })
        .map(|r| (r["symbol"].as_str().unwrap_or_default().to_string(), r))
        .min_by_key(|(_, r)| r.get("deliveryTime").and_then(json_number).unwrap_or(0.0) as i64)
}

/// A derivative class: far limit, round trip at the minimum, position row, wallet.
fn derivative(p: &Probe, tag: &str, category: &str, symbol: &str, row: &Value, coin: &str) {
    let tick = Probe::number(row, "priceFilter", "tickSize");
    let step = Probe::number(row, "lotSizeFilter", "qtyStep");
    let min_qty = Probe::number(row, "lotSizeFilter", "minOrderQty");
    let min_notional = Probe::number(row, "lotSizeFilter", "minNotionalValue");
    let mark = p.price(category, symbol);
    assert!(mark > 0.0 && tick > 0.0 && step > 0.0, "{symbol}: row {row}");
    // The inverse quantity is USD contracts (a notional), the linear one base units.
    let inverse = category == "inverse";
    let usd = (min_notional * 1.6).max(8.0);
    let qty = if inverse {
        qty_worth(usd, 1.0, min_qty, step)
    } else {
        qty_worth(usd, mark, min_qty, step)
    };
    let qty_s = format_to_step_f(qty, step);

    p.raw(
        &format!("leverage-read-{tag}"),
        "/v5/position/list",
        "GET",
        &[("category", json!(category)), ("symbol", json!(symbol))],
    );
    let wallet0 = p.wallet_coin(coin);

    let far = format_to_step_f(mark * 0.6, tick);
    let link = p.rest_order(
        &format!("{tag}-far"),
        category,
        symbol,
        vec![
            ("side", json!("Buy")),
            ("orderType", json!("Limit")),
            ("qty", json!(qty_s)),
            ("price", json!(far)),
            ("timeInForce", json!("GTC")),
            ("positionIdx", json!(0)),
            ("reduceOnly", json!(false)),
        ],
    );
    if let Some(link) = link {
        p.echo_and_cancel(&format!("{tag}-far"), category, symbol, &link);
    }

    // A far STOP (a native conditional) as the bracket's stop leg would place it.
    let trigger = format_to_step_f(mark * 0.6, tick);
    let link = p.rest_order(
        &format!("{tag}-far-stop"),
        category,
        symbol,
        vec![
            ("side", json!("Sell")),
            ("orderType", json!("Market")),
            ("qty", json!(qty_s)),
            ("triggerPrice", json!(trigger)),
            ("triggerDirection", json!(2)),
            ("triggerBy", json!("LastPrice")),
            ("positionIdx", json!(0)),
            ("reduceOnly", json!(false)),
        ],
    );
    if let Some(link) = link {
        p.echo_and_cancel(&format!("{tag}-far-stop"), category, symbol, &link);
    }

    // The round trip at the minimum.
    let buy = p.rest_order(
        &format!("{tag}-mkt-buy"),
        category,
        symbol,
        vec![
            ("side", json!("Buy")),
            ("orderType", json!("Market")),
            ("qty", json!(qty_s)),
            ("positionIdx", json!(0)),
            ("reduceOnly", json!(false)),
        ],
    );
    if let Some(link) = buy {
        p.executions(&format!("{tag}-mkt-buy"), category, symbol);
        p.echo_and_cancel(&format!("{tag}-mkt-buy"), category, symbol, &link);
        let row = p.position(&format!("{tag}-open"), category, symbol);
        println!("MEASURE {tag} position row after the buy: {row:?}");
        p.raw(
            &format!("wallet-{tag}-open"),
            "/v5/account/wallet-balance",
            "GET",
            &[("accountType", json!("UNIFIED"))],
        );
        let sell = p.rest_order(
            &format!("{tag}-mkt-sell"),
            category,
            symbol,
            vec![
                ("side", json!("Sell")),
                ("orderType", json!("Market")),
                ("qty", json!(qty_s)),
                ("positionIdx", json!(0)),
                ("reduceOnly", json!(true)),
            ],
        );
        if let Some(link) = sell {
            p.executions(&format!("{tag}-mkt-sell"), category, symbol);
            p.echo_and_cancel(&format!("{tag}-mkt-sell"), category, symbol, &link);
        }
        let row = p.position(&format!("{tag}-flat"), category, symbol);
        println!("MEASURE {tag} position row after the sell: {row:?}");
    }
    let wallet1 = p.wallet_coin(coin);
    println!("MEASURE {tag} {coin} wallet: before={wallet0} after={wallet1}");
}

#[test]
#[ignore = "network + demo creds, mutates the demo account for seconds (see module doc)"]
fn classes_dated_linear_future() {
    let Some(p) = probe() else { return };
    // The nearest ETH dated future that is Trading and more than a day from its delivery: the deepest book.
    let env = p.raw(
        "list-linear-dated",
        "/v5/market/instruments-info",
        "GET",
        &[("category", json!("linear")), ("limit", json!(1000))],
    );
    let list =
        Probe::result(&env).get("list").and_then(Value::as_array).cloned().unwrap_or_default();
    let pick = list
        .into_iter()
        .filter(|r| {
            r.get("contractType").and_then(Value::as_str) == Some("LinearFutures")
                && r.get("status").and_then(Value::as_str) == Some("Trading")
                && r["symbol"].as_str().is_some_and(|s| s.starts_with(DATED_LINEAR_BASE))
                && r.get("deliveryTime").and_then(json_number).unwrap_or(0.0)
                    > (now_ms() + 86_400_000) as f64
        })
        .min_by_key(|r| r.get("deliveryTime").and_then(json_number).unwrap_or(0.0) as i64);
    let Some(row) = pick else { panic!("no Trading {DATED_LINEAR_BASE}* LinearFutures row") };
    let symbol = row["symbol"].as_str().unwrap().to_string();
    println!("MEASURE dated linear symbol {symbol} deliveryTime {}", row["deliveryTime"]);
    // The grid read the way the exec thread reads one symbol (the linear category answers for it).
    p.instrument("linear", &symbol);
    derivative(&p, "dated", "linear", &symbol, &row, "USDT");
}

#[test]
#[ignore = "network + demo creds, mutates the demo account for seconds (see module doc)"]
fn classes_inverse() {
    let Some(p) = probe() else { return };
    // The measured refusal of the first run (110101): an inverse contract needs its SETTLEMENT coin switched on
    // as collateral. This probe switches BTC on for its own run and puts the switch back as it found it.
    let coin = INVERSE_COIN;
    let info = p.raw(
        "collateral-info-before",
        "/v5/account/collateral-info",
        "GET",
        &[("currency", json!(coin))],
    );
    let was_on = Probe::first_row(&info)
        .and_then(|r| r.get("collateralSwitch").and_then(Value::as_bool))
        .unwrap_or(false);
    let _restore = CollateralGuard { probe: &p, coin, was_on };
    if !was_on {
        p.raw(
            "collateral-switch-on",
            "/v5/account/set-collateral-switch",
            "POST",
            &[("coin", json!(coin)), ("collateralSwitch", json!("ON"))],
        );
    }
    p.raw("collateral-info-on", "/v5/account/collateral-info", "GET", &[("currency", json!(coin))]);
    // The inverse perpetual, read through BOTH categories (the linear one answers for it: measured 2026-09-16).
    let via_linear = p.instrument("linear", INVERSE_PERP);
    println!("MEASURE inverse perp via the linear category: {via_linear:?}");
    let Some(row) = p.instrument("inverse", INVERSE_PERP) else { panic!("no {INVERSE_PERP} row") };
    derivative(&p, "inverse-perp", "inverse", INVERSE_PERP, &row, coin);

    // A dated inverse future of the same base coin, the nearest.
    if let Some((symbol, row)) = listed(&p, "inverse", INVERSE_DATED_BASE, |r| {
        r.get("contractType").and_then(Value::as_str) == Some("InverseFutures")
    }) {
        println!("MEASURE dated inverse symbol {symbol} deliveryTime {}", row["deliveryTime"]);
        derivative(&p, "inverse-dated", "inverse", &symbol, &row, coin);
    }
}

/// Puts a coin's collateral switch back to what the probe found (the demo account is left as it was).
struct CollateralGuard<'a> {
    probe: &'a Probe,
    coin: &'a str,
    was_on: bool,
}

impl Drop for CollateralGuard<'_> {
    fn drop(&mut self) {
        if !self.was_on {
            self.probe.raw(
                "collateral-switch-restore",
                "/v5/account/set-collateral-switch",
                "POST",
                &[("coin", json!(self.coin)), ("collateralSwitch", json!("OFF"))],
            );
        }
    }
}

/// A coin's own switch as `GET account/collateral-info?currency=<coin>` states it (the `CAPTURE` line is the answer);
/// `None` when the read is refused or lists no row for the coin.
fn collateral_switch(p: &Probe, tag: &str, coin: &str) -> Option<bool> {
    let info = p.raw(tag, "/v5/account/collateral-info", "GET", &[("currency", json!(coin))]);
    let rows = Probe::result(&info).get("list")?.as_array()?.clone();
    rows.iter().find(|row| row["currency"] == coin)?.get("collateralSwitch")?.as_bool()
}

/// The keys of a wallet coin row the fixture keeps, those the row carries (an absent key stays absent).
const WALLET_COIN_KEPT: [&str; 7] = [
    "coin",
    "walletBalance",
    "equity",
    "usdValue",
    "borrowAmount",
    "collateralSwitch",
    "marginCollateral",
];

/// One read of the request the reconcile pass makes for a spot pair of `coin` (`wallet-balance`, `UNIFIED`,
/// `coin=`), polled for at most five seconds until `settled` holds of the coin's row: the whole envelope is the
/// `CAPTURE` line, and the account's margin figures with the coin row's [`WALLET_COIN_KEPT`] keys the `CAPTURED`
/// line, returned (a `result`, as the reconcile parser reads it).
fn coin_wallet(p: &Probe, name: &str, coin: &str, settled: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let env = p.raw(
            name,
            "/v5/account/wallet-balance",
            "GET",
            &[("accountType", json!("UNIFIED")), ("coin", json!(coin))],
        );
        let account = Probe::result(&env)["list"][0].clone();
        let rows = account["coin"].as_array().cloned().unwrap_or_default();
        let row = rows.into_iter().find(|row| row["coin"] == coin).unwrap_or(Value::Null);
        if settled(&row) || Instant::now() >= deadline {
            let kept: serde_json::Map<String, Value> = WALLET_COIN_KEPT
                .iter()
                .filter_map(|key| row.get(*key).map(|value| ((*key).to_string(), value.clone())))
                .collect();
            let mut figures = json!({"coin": [kept]});
            for key in [
                "accountType",
                "totalEquity",
                "totalMarginBalance",
                "totalAvailableBalance",
                "totalInitialMargin",
                "totalMaintenanceMargin",
            ] {
                figures[key] = account[key].clone();
            }
            let result = json!({"list": [figures]});
            println!("CAPTURED {name}: {result}");
            return result;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Writes a coin's collateral switch.
fn write_switch(p: &Probe, coin: &str, on: bool) {
    let word = if on { "ON" } else { "OFF" };
    p.raw(
        &format!("collateral-switch-{word}"),
        "/v5/account/set-collateral-switch",
        "POST",
        &[("coin", json!(coin)), ("collateralSwitch", json!(word))],
    );
}

/// Puts a coin's switch back to what `classes_coin_collateral_switch` found, on EVERY exit path: `flipped` is set
/// before the run writes it the other way, and cleared only once a read shows it back where it was.
struct CollateralBack<'a> {
    probe: &'a Probe,
    coin: &'a str,
    found: bool,
    flipped: bool,
}

impl Drop for CollateralBack<'_> {
    fn drop(&mut self) {
        if self.flipped {
            write_switch(self.probe, self.coin, self.found);
        }
    }
}

#[test]
#[ignore = "network + demo creds, flips the demo account's BTC collateral switch for seconds and puts it back (see module doc)"]
fn classes_coin_collateral_switch() {
    let coin = "BTC";
    let directory = vike_secrets::smoke_directory();
    let label = demo_label(&directory);
    let Some(account) = directory.account_row("bybit", &label, AccountTier::Demo).cloned() else {
        println!("SKIP: no active bybit demo account, nothing is sent");
        return;
    };
    // which account, venue and tier, before anything is written; the host is the demo's (`seed_endpoints(Demo)`)
    println!(
        "MEASURED account: bybit #{} label {:?} tier {:?}, host {}",
        account.id,
        account.label,
        account.tier,
        seed_endpoints(AccountTier::Demo).rest
    );
    assert_eq!(account.tier, AccountTier::Demo, "this measurement writes the account: DEMO ONLY");
    let Some(p) = probe() else { return };

    // -- nothing may lean on the coin while its switch is off: no inverse position or order settled in it, no borrow --
    let settled_in = [("category", json!("inverse")), ("settleCoin", json!(coin))];
    let positions = p.raw("positions-inverse", "/v5/position/list", "GET", &settled_in);
    let orders = p.raw("orders-inverse", "/v5/order/realtime", "GET", &settled_in);
    let listed = |env: &Option<Value>| {
        Probe::result(env).get("list").and_then(Value::as_array).cloned().map(|rows| {
            rows.into_iter().filter(|row| row.get("size").is_none_or(|size| size != "0")).count()
        })
    };
    let (Some(0), Some(0)) = (
        if Probe::ok(&positions) { listed(&positions) } else { None },
        if Probe::ok(&orders) { listed(&orders) } else { None },
    ) else {
        println!(
            "SKIP: the demo account holds, or could not be shown not to hold, {coin}-settled inverse positions or orders; nothing is written"
        );
        return;
    };
    let wallet = p.raw(
        "wallet-all",
        "/v5/account/wallet-balance",
        "GET",
        &[("accountType", json!("UNIFIED"))],
    );
    let all = Probe::result(&wallet)["list"][0].clone();
    let figure = |row: &Value, key: &str| row.get(key).and_then(json_number).unwrap_or(0.0);
    let held = all["coin"].as_array().into_iter().flatten().find(|row| row["coin"] == coin);
    let (coin_usd, borrowed) =
        held.map_or((0.0, 0.0), |row| (figure(row, "usdValue"), figure(row, "borrowAmount")));
    let margin = figure(&all, "totalInitialMargin").max(figure(&all, "totalMaintenanceMargin"));
    let without_coin = figure(&all, "totalMarginBalance") - coin_usd;
    println!(
        "MEASURED before the write: {coin} usdValue {coin_usd} borrowAmount {borrowed}, margin balance without it {without_coin}, margin {margin}"
    );
    if !Probe::ok(&wallet) || borrowed != 0.0 || without_coin < 10.0 * margin {
        println!(
            "SKIP: {coin} is borrowed, or the account's margin leans on it, or the wallet was not read; nothing is written"
        );
        return;
    }

    // -- the three reads: the switch as found, the other way, and back --
    let Some(found) = collateral_switch(&p, "collateral-info-found", coin) else {
        println!(
            "SKIP: the demo account's {coin} collateral switch was not readable, nothing is written"
        );
        return;
    };
    let word = |on: bool| if on { "on" } else { "off" };
    fn reads_as(on: bool) -> impl Fn(&Value) -> bool {
        move |row| row["collateralSwitch"] == on
    }
    coin_wallet(&p, &format!("wallet_{}", word(found)), coin, reads_as(found));
    let mut back = CollateralBack { probe: &p, coin, found, flipped: true };
    write_switch(&p, coin, !found);
    let now = collateral_switch(&p, "collateral-info-flipped", coin);
    println!("MEASURED {coin} collateral switch after the write {:?}: {now:?}", word(!found));
    coin_wallet(&p, &format!("wallet_{}", word(!found)), coin, reads_as(!found));
    write_switch(&p, coin, found);
    let now = collateral_switch(&p, "collateral-info-restored", coin);
    back.flipped = now != Some(found);
    coin_wallet(&p, &format!("wallet_{}_again", word(found)), coin, reads_as(found));
    assert_eq!(now, Some(found), "the {coin} collateral switch must read back as it was found");
}

#[test]
#[ignore = "network + demo creds, mutates the demo account for seconds (see module doc)"]
fn classes_option() {
    let Some(p) = probe() else { return };
    let Some((symbol, row)) = listed(&p, "option", "BTC-", |r| {
        r.get("optionsType").and_then(Value::as_str) == Some("Call")
    }) else {
        println!("MEASURE option: the demo lists no BTC call");
        return;
    };
    let tick = Probe::number(&row, "priceFilter", "tickSize");
    let step = Probe::number(&row, "lotSizeFilter", "qtyStep");
    let min_qty = Probe::number(&row, "lotSizeFilter", "minOrderQty");
    let min_price = Probe::number(&row, "priceFilter", "minPrice");
    println!(
        "MEASURE option symbol {symbol}: tick {tick} step {step} min qty {min_qty} min price {min_price}"
    );
    p.raw(
        "option-ticker",
        "/v5/market/tickers",
        "GET",
        &[("category", json!("option")), ("symbol", json!(symbol))],
    );
    let link = p.rest_order(
        "option-far",
        "option",
        &symbol,
        vec![
            ("side", json!("Buy")),
            ("orderType", json!("Limit")),
            ("qty", json!(format_to_step_f(min_qty, step))),
            ("price", json!(format_to_step_f(min_price, tick))),
            ("timeInForce", json!("GTC")),
        ],
    );
    if let Some(link) = link {
        p.echo_and_cancel("option-far", "option", &symbol, &link);
    }
    p.raw(
        "option-positions",
        "/v5/position/list",
        "GET",
        &[("category", json!("option")), ("symbol", json!(symbol))],
    );
}
