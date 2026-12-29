//! What Hyperliquid's two wallets read while a SPOT coin is held beside an open PERPETUAL, on the **testnet**
//! (decision 0276, question 5): a MEASUREMENT with real testnet orders that FILL, and the proof of ONE figure against
//! the venue, a unified account's balance (the paragraph "On a unified account", below).
//!
//!     MSYS_NO_PATHCONV=1 BOX=the CI box LANE=<pinned> just the CI box <branch> env \
//!       VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-hyperliquid --test hyperliquid_smokes -- --ignored --nocapture hyperliquid_spot_beside_perpetual_smoke::
//!
//! The bridge reads ONE balance figure (`crates/bridges/hyperliquid/src/reconcile/mod.rs`'s `read_balance`: the perp
//! wallet's `marginSummary.accountValue`, or the spot wallet's USDC `total`, by the mount's class and the account's
//! `userAbstraction` word), and neither was ever read with a position open. (Since the 2026-12-27 run a unified
//! account's figure is that `total` less its open perpetuals' unrealized PnL, which the run found inside it: the
//! `bridge` figures a new run prints are cash.) This reads the word, then
//! `spotClearinghouseState` and `clearinghouseState` five times: flat (A), with the smallest `BTCUSDC.P` long open
//! (B, and B again five seconds later so the mark has moved), after a market BUY of a few `PURRUSDC` lots (C), and
//! with the coin sold back and the perpetual closed (D). Beside each read it prints what the bridge's own balance
//! read answers for a perpetual mount and for a spot mount.
//!
//! On a unified account each of the five reads also PROVES that figure against the venue ([`snapshot`]). The bridge's
//! read for both mounts is taken BETWEEN two reads of both wallets, and it must equal the USDC `total` less the open
//! perpetuals' `unrealizedPnl` of the read before it. The one allowance is what those two venue figures themselves
//! moved by from the read before to the read after, plus [`ROUNDING`]: the mark moves between requests, and the
//! bridge's two are not one instant either. A read counts only when the unrealized PnL is over four times that
//! allowance, so a figure that still held it would miss by three; otherwise it is taken again ([`PROOF_PASSES`]).
//! With nothing open the figure must be the USDC `total` to the bit. The run FAILS unless a read with the perpetual
//! open and the flat read after it both proved the figure: an `UNPROVEN` line is never a pass.
//!
//! ORDER-PLACING, **TESTNET ONLY**: the demo tier is the only one this file loads credentials at (`common`'s
//! `demo_credentials`), and the first thing the test does after loading them is assert the network is the testnet.
//! Every order goes through the real exec client as a MARKET order (an emulated `Ioc`), each just over the venue's
//! 10 USD minimum. It changes no account mode, moves no funds between the wallets and asks no faucet (the mode
//! steps below do, apart from it). It sends
//! nothing unless the account holds no `BTCUSDC.P` position and no resting order on either instrument, both books
//! are inside the client's band, and the wallet that pays a leg holds [`LEG_FREE_USDC_FLOOR`]: each refusal is one
//! `SKIP:` line naming the reason (a spot leg that cannot be paid is skipped alone, and the perpetual half still
//! runs). A `Drop` guard sells the bought coin, closes the perpetual and cancels the run's own orders on every exit
//! path; a run killed from outside skips it: run the READ-ONLY half
//! (`hyperliquid_both_wallets_as_they_stand`: both wallets, the resting orders and the day's ledger, no order sent)
//! and close what it shows by hand. ⚠ The venue takes a spot BUY's commission in the coin and trades whole lots, so
//! the sale leaves less than one lot unsold; the 2026-12-27 run's spot wallet listed no row for it afterwards.
//!
//! **The mode steps** (the spec "a spot coin the venue does not take as collateral", section 2's `default` and
//! `portfolioMargin` rows) are the three tests after the read-only half, run by name in this order around the
//! measurement: `hyperliquid_account_mode_two_wallets` (the account to `disabled`, two wallets, and
//! [`PERP_WALLET_USDC`] moved into the perp wallet), the measurement, `hyperliquid_account_mode_portfolio_margin` (the
//! perp wallet's USDC back to spot, then `portfolioMargin` asked; the measurement again if the venue takes it) and
//! `hyperliquid_account_mode_unified_again` (the perp wallet's USDC back to spot, `unifiedAccount`, both wallets read).
//! Unlike the measurement they WRITE the account: its mode (`agentSetAbstraction`, an L1 action the key signs for its
//! master) and its USDC split (`usdClassTransfer`, which only the master's own key can move). Before every write
//! each prints the account row's id and tier and refuses unless it is the demo tier on the testnet; each `CAPTURES`
//! the venue's answer and the word it reads after. The last one asserts the account reads `unifiedAccount` with an
//! empty perp wallet.
//!
//! Each wallet read is one `CAPTURED` line: the measurement's own record, for its report. ⚠ It is NOT a fixture
//! row. A fixture ships in the public mirror and the venue's public tape names the account's address beside every
//! fill, so the saved file
//! (`crates/bridges/hyperliquid/tests/fixtures/balance/testnet_spot_beside_perpetual_2026-12-27.json`, read offline
//! by `crates/bridges/hyperliquid/src/reconcile/reconcile_tests.rs`'s `SPOT_BESIDE_PERPETUAL`) keeps only the SHAPE
//! of these reads, with round stand-in amounts that keep their identities: a measured cost or position value
//! factors into its fill's price and size. No fill, order or trade row is captured at all (the run's fills are
//! `MEASURED` lines, for the reader of the log only), and a captured body is printed without what that tape could
//! match directly: an address, a hash, an id, an exact time, and a position row's entry price and size
//! ([`blank_addresses`]). `vike_bridge_core::capture`'s sanitizer is not used: it judges a key by its name and would
//! blank `token`, which is the measurement. Nothing secret is printed, and the account's address never is.

use crate::common;
use crate::ingest::{Pull, pump_until, words};
use common::demo_credentials;

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_execution::recon::ReconcileClient;
use vike_execution::{ExecutionClient, event_channel};
use vike_hyperliquid::ReconcileClientHyperliquid;
use vike_hyperliquid::account::user_signed::transfer;
use vike_hyperliquid::instrument::properties::{HyperliquidInstruments, SharedInstruments};
use vike_hyperliquid::instrument::symbology::InstrumentRef;
use vike_hyperliquid::signing::Signer;
use vike_hyperliquid::test_support::{
    hold_kept_rows, post_testnet_exchange, seed_execution_urls, seed_transport,
};
use vike_hyperliquid::transport::HyperliquidTransport;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    AccountTier, AssetClass, OrderCancelIntent, OrderRequest, OrderType, Venue, VenueNetwork,
    now_ms,
};
use vike_order_sessions::test_support::{key, table};

/// The perpetual the coin is held beside, by its USER name (decision 0290).
const PERPETUAL: &str = "BTCUSDC.P";
/// The spot pair bought beside it: the testnet's one USDC pair with a deep, tight book (read 2026-12-27).
const PAIR: &str = "PURRUSDC";
const VENUE: Venue = Venue::Hyperliquid;
/// What each order is worth: just over the venue's 10 USD minimum.
const ORDER_USD: f64 = 11.0;
/// The least free USDC the wallet paying a leg must hold: about twice the leg's order.
const LEG_FREE_USDC_FLOOR: f64 = 25.0;
/// How far from the mid a book's touch may sit: inside the exec client's 5% emulated-market band.
const TOUCH_BAND: f64 = 0.04;

/// How often a read is taken again when the venue's own figures moved too far across it to prove the bridge's.
const PROOF_PASSES: usize = 5;
/// The venue's decimal strings through `f64`: the allowance a proof keeps when nothing moved.
const ROUNDING: f64 = 1e-9;

/// A number the venue wrote as a decimal string (0 when absent).
fn number(v: &Value) -> f64 {
    v.as_str().and_then(|text| text.parse().ok()).unwrap_or(0.0)
}

/// The spot wallet's row of `coin` (`Null` when the wallet lists none: the venue omits a coin it holds none of).
fn wallet_row(spot: &Value, coin: &str) -> Value {
    let mut rows = spot["balances"].as_array().into_iter().flatten();
    rows.find(|row| row["coin"] == coin).cloned().unwrap_or(Value::Null)
}

/// The perp wallet's position row of `coin` (`Null` when it holds none).
fn position_row(perpetual: &Value, coin: &str) -> Value {
    let mut rows = perpetual["assetPositions"].as_array().into_iter().flatten();
    rows.find(|row| row["position"]["coin"] == coin)
        .map(|row| row["position"].clone())
        .unwrap_or(Value::Null)
}

/// The signed size the perp wallet holds on `coin` (0 when flat: the venue omits a closed position).
fn position_size(perpetual: &Value, coin: &str) -> f64 {
    number(&position_row(perpetual, coin)["szi"])
}

/// The spot wallet's USDC `total` and the sum of the open perpetuals' `unrealizedPnl`: the two venue figures a
/// unified account's balance is made of (`crates/bridges/hyperliquid/src/reconcile/mod.rs`'s `read_balance`).
fn total_and_unrealized(spot: &Value, perpetual: &Value) -> (f64, f64) {
    let rows = perpetual["assetPositions"].as_array().into_iter().flatten();
    (
        number(&wallet_row(spot, vike_model::USDC)["total"]),
        rows.map(|row| number(&row["position"]["unrealizedPnl"])).sum(),
    )
}

/// What the venue's public tape, which names the account beside every fill, could match a captured body by: an
/// order's and a trade's ids, a hash, an exact time, and a position row's entry price and size (with the two
/// figures that are that size at the mark, and the return that is the entry again).
const TAPE_MATCHED: &[&str] = &[
    "oid",
    "tid",
    "cloid",
    "hash",
    "time",
    "timestamp",
    "entryPx",
    "szi",
    "positionValue",
    "marginUsed",
    "returnOnEquity",
    "liquidationPx",
];

/// `text` with every `0x` address (40 hex digits) or hash (64) in it blanked, inside a sentence too: a refusal names
/// the account it resolved ("User: 0x…").
fn blank_in_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("0x") {
        out.push_str(&rest[..at]);
        let hex = rest[at + 2..].bytes().take_while(u8::is_ascii_hexdigit).count();
        if matches!(hex, 40 | 64) {
            out.push_str(&format!("[redacted:0x{hex}]"));
        } else {
            out.push_str(&rest[at..at + 2 + hex]);
        }
        rest = &rest[at + 2 + hex..];
    }
    out.push_str(rest);
    out
}

/// Blanks every `0x` address (40 hex digits) and transaction hash (64) left in a value (an address IS the account),
/// and every value under a [`TAPE_MATCHED`] key.
fn blank_addresses(v: &mut Value) {
    match v {
        Value::String(s) if s.contains("0x") => *s = blank_in_text(s),
        Value::Array(rows) => rows.iter_mut().for_each(blank_addresses),
        Value::Object(map) => {
            for (name, value) in map.iter_mut() {
                if TAPE_MATCHED.contains(&name.as_str()) {
                    *value = json!("[redacted]");
                } else {
                    blank_addresses(value);
                }
            }
        }
        _ => {}
    }
}

/// Prints one venue answer, scrubbed: ONE `CAPTURED` line.
fn captured(name: &str, raw: &Value) {
    let mut frame = raw.clone();
    blank_addresses(&mut frame);
    println!("CAPTURED {name}: {frame}");
}

/// A MARKET order of this run, its order client id tagged by leg (`po` perpetual open, `sb` spot buy, `ss` spot
/// sell, `pc` perpetual close).
fn market(symbol: &str, tag: &str, side: i32, qty: f64, reduce_only: bool) -> OrderRequest {
    OrderRequest {
        order_client_id: key(&format!("vtsbp{tag}{}", now_ms() % 100_000_000)),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        qty,
        order_type: OrderType::Market,
        reduce_only,
        timestamp: now_ms(),
        ..Default::default()
    }
}

/// Whether both touches of `coin`'s book sit within [`TOUCH_BAND`] of `mid`, so a market order either way matches.
fn book_is_inside_the_band(transport: &HyperliquidTransport, coin: &str, mid: f64) -> bool {
    let Ok(book) = transport.info(&json!({ "type": "l2Book", "coin": coin })) else {
        return false;
    };
    let touch = |side: usize| number(&book["levels"][side][0]["px"]);
    let (bid, ask) = (touch(0), touch(1));
    println!("MEASURED {coin} book: bid {bid} ask {ask} mid {mid}");
    bid > mid * (1.0 - TOUCH_BAND) && ask > 0.0 && ask < mid * (1.0 + TOUCH_BAND)
}

/// What the run holds open, undone on EVERY exit path, a panic included: the coin it bought is sold back, the
/// perpetual closed reduce-only, and an order of this run still resting cancelled. Each step reads the venue first,
/// so asking twice sends nothing twice.
struct BesidePerpetual {
    client: ExecutionClientActor,
    transport: HyperliquidTransport,
    master: String,
    perpetual: InstrumentRef,
    pair: InstrumentRef,
    /// The pair's coin the spot wallet held before the run: only what the run added is sold back.
    coin_before: f64,
    /// This run's orders, each with the cloid the venue lists it under.
    sent: Vec<(OrderIdKey, String)>,
    /// Whether the account's collateral is its spot USDC: only then is the bridge's figure proven ([`snapshot`]).
    unified: bool,
    /// The reads at which the bridge's figure was proven against the venue, by name.
    proven: RefCell<Vec<String>>,
}

impl BesidePerpetual {
    fn info(&self, kind: &str) -> Result<Value, String> {
        self.transport
            .info(&json!({ "type": kind, "user": self.master }))
            .map_err(|e| e.to_string())
    }

    /// Both wallets, the spot one first.
    fn wallets(&self) -> Result<(Value, Value), String> {
        Ok((self.info("spotClearinghouseState")?, self.info("clearinghouseState")?))
    }

    /// The pair's lot.
    fn lot(&self) -> f64 {
        10f64.powi(-(self.pair.sz_decimals as i32))
    }

    fn send(&mut self, order: &OrderRequest) {
        if let Some(cloid) = self.client.wire_id_for(order.order_client_id, &table()) {
            self.sent.push((order.order_client_id, table().render(cloid).to_string()));
        }
        if let Err(why) = self.client.submit(order, &table()) {
            println!("MEASURED {} was not sent: {why}", table().render(order.order_client_id));
        }
    }

    /// Sells back the whole lots of the coin the run added. `None` when there is none, or it cannot be sold.
    fn sell_coin(&mut self) -> Option<OrderRequest> {
        let (spot, _) = self
            .wallets()
            .map_err(|e| {
                println!("CLEANUP could not read the spot wallet ({e}): CHECK {PAIR} BY HAND")
            })
            .ok()?;
        let added = number(&wallet_row(&spot, &self.pair.base)["total"]) - self.coin_before;
        let lots = (added / self.lot() + 1e-9).floor() * self.lot();
        if lots <= 0.0 {
            return None;
        }
        let order = market(PAIR, "ss", -1, lots, false);
        self.send(&order);
        Some(order)
    }

    /// Closes the perpetual position at market, REDUCE-ONLY (it can never open the other side). `None` when flat.
    fn close_perpetual(&mut self) -> Option<OrderRequest> {
        let (_, perpetual) = self
            .wallets()
            .map_err(|e| {
                println!("CLEANUP could not read the position ({e}): CHECK {PERPETUAL} BY HAND")
            })
            .ok()?;
        let held = position_size(&perpetual, &self.perpetual.coin);
        if held == 0.0 {
            return None;
        }
        let order = market(PERPETUAL, "pc", vike_model::closing_side(held), held.abs(), true);
        self.send(&order);
        Some(order)
    }

    /// The run's orders the venue still lists as resting (none ever should: each is an `Ioc`).
    fn resting(&self) -> Result<Vec<OrderIdKey>, String> {
        let open = self.info("frontendOpenOrders")?;
        let listed =
            |cloid: &str| open.as_array().into_iter().flatten().any(|o| o["cloid"] == cloid);
        Ok(self.sent.iter().filter(|(_, cloid)| listed(cloid)).map(|(id, _)| *id).collect())
    }
}

impl Drop for BesidePerpetual {
    fn drop(&mut self) {
        // Never panics: this runs while an assertion may already be unwinding.
        let resting = self.resting().unwrap_or_default();
        for order in &resting {
            let _ = self.client.cancel(*order, &table(), OrderCancelIntent::Unspecified);
        }
        let sold = self.sell_coin().is_some();
        let closed = self.close_perpetual().is_some();
        if sold || closed || !resting.is_empty() {
            println!(
                "CLEANUP sold the coin: {sold}, closed the perpetual: {closed}, cancelled {}",
                resting.len()
            );
            // The client's own drop joins its thread; give the orders the time to go out first.
            std::thread::sleep(Duration::from_secs(6));
        }
    }
}

/// The lane until `order` ends (filled, refused or cancelled), then the rows that land behind its answer.
fn ended(pull: &mut Pull, seen: &mut Vec<Event>, started: Instant, order: &OrderRequest) {
    let id = order.order_client_id;
    pump_until(pull, seen, Some(started), 25, |s| {
        let w = words(s, &id);
        w.contains(&"Filled") || w.contains(&"Rejected") || w.contains(&"Canceled")
    });
    pump_until(pull, seen, Some(started), 3, |_| false);
    println!("MEASURED {} lane: {:?}", table().render(id), words(seen, &id));
}

/// One read of both wallets once `settled` says the last order shows in them (polled for at most five seconds; the
/// last answer is returned either way): the figures on a `MEASURED` line, with what the bridge's own balance read
/// answers for each mount, and both bodies `CAPTURED` (scrubbed: [`blank_addresses`]).
///
/// The bridge's read is taken BETWEEN that read and one more of both wallets, and on a unified account it is proven
/// against them (the module doc's paragraph "On a unified account"): a `PROVEN` line and a row of `run.proven`, a
/// panic when the figure is another, an `UNPROVEN` line when no pass of [`PROOF_PASSES`] could tell.
fn snapshot(
    run: &BesidePerpetual,
    bridge: &[(&str, ReconcileClientHyperliquid)],
    name: &str,
    settled: impl Fn(&Value, &Value) -> bool,
) -> (Value, Value) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut spot, mut perpetual) = loop {
        let read = run.wallets().expect("both wallets read");
        if settled(&read.0, &read.1) || Instant::now() >= deadline {
            break read;
        }
        std::thread::sleep(Duration::from_millis(400));
    };
    // `moved`: what the venue's own two figures changed by from the read before the bridge's to the read after it.
    let mut pass = 1;
    let (reads, total, unrealized, moved, open, proved) = loop {
        let reads: Vec<_> =
            bridge.iter().map(|(mount, client)| (*mount, client.fetch_balance())).collect();
        let after = run.wallets().expect("both wallets read");
        let (total, unrealized) = total_and_unrealized(&spot, &perpetual);
        let (total_after, unrealized_after) = total_and_unrealized(&after.0, &after.1);
        let moved = (total_after - total).abs() + (unrealized_after - unrealized).abs();
        let open = perpetual["assetPositions"].as_array().is_some_and(|rows| !rows.is_empty());
        let proved = reads.iter().all(|(_, read)| matches!(read, Ok(Some(_))))
            && if open { unrealized.abs() > 4.0 * (moved + ROUNDING) } else { moved == 0.0 };
        if proved || pass == PROOF_PASSES {
            break (reads, total, unrealized, moved, open, proved);
        }
        pass += 1;
        (spot, perpetual) = after;
    };
    let figures: Vec<Value> = reads
        .iter()
        .map(|(mount, read)| match read {
            Ok(figure) => json!({ "mount": mount, "figure": figure }),
            Err(e) => json!({ "mount": mount, "refused": format!("{e:?}") }),
        })
        .collect();
    let coin = wallet_row(&spot, &run.pair.base);
    let usdc = wallet_row(&spot, vike_model::USDC);
    let position = position_row(&perpetual, &run.perpetual.coin);
    println!(
        "MEASURED {name}: {}",
        json!({
            "spot": {
                "USDC": { "total": usdc["total"], "hold": usdc["hold"] },
                "coin": { "total": coin["total"], "hold": coin["hold"], "entryNtl": coin["entryNtl"] },
            },
            "perpetual": {
                "marginSummary": perpetual["marginSummary"],
                "crossMarginSummary": perpetual["crossMarginSummary"],
                "crossMaintenanceMarginUsed": perpetual["crossMaintenanceMarginUsed"],
                "withdrawable": perpetual["withdrawable"],
                "position": {
                    "szi": position["szi"], "entryPx": position["entryPx"],
                    "positionValue": position["positionValue"],
                    "unrealizedPnl": position["unrealizedPnl"], "marginUsed": position["marginUsed"],
                },
            },
            "bridge": figures,
        })
    );
    captured(&format!("{name}_spot"), &spot);
    captured(&format!("{name}_perpetual"), &perpetual);
    // The proof comes last, so a figure that fails it leaves the read it failed against on the lines above.
    if run.unified && proved {
        let figures =
            reads.iter().filter_map(|(mount, read)| Some((mount, (*read.as_ref().ok()?)?)));
        for (mount, figure) in figures {
            if open {
                assert!(
                    (figure - (total - unrealized)).abs() <= moved + ROUNDING,
                    "{name}: the {mount} mount's figure {figure} is not the USDC total {total} less the unrealized \
                     PnL {unrealized} (the venue's figures moved {moved} across the read)"
                );
            } else {
                assert_eq!(
                    figure, total,
                    "{name}: nothing open, the {mount} mount reads the USDC total to the bit"
                );
            }
        }
        println!(
            "PROVEN {name}: pass {pass}, both mounts read the USDC total {total} less the unrealized PnL \
             {unrealized} (the venue's figures moved {moved} across the read)"
        );
        run.proven.borrow_mut().push(name.to_string());
    } else if run.unified {
        println!(
            "UNPROVEN {name}: the venue's figures moved {moved} across the last of {PROOF_PASSES} reads, against an \
             unrealized PnL of {unrealized}, or a mount read no figure"
        );
    }
    (spot, perpetual)
}

#[test]
#[ignore = "network + TESTNET creds: a MEASUREMENT with real testnet orders that FILL (a small BTC perpetual, a few PURR), run manually (see the module doc)"]
fn hyperliquid_balance_reads_with_a_spot_coin_beside_a_perpetual() {
    vike_log::test_init();
    let Some(creds) = demo_credentials() else { return };
    assert_eq!(creds.network, VenueNetwork::Testnet, "this smoke places real orders: TESTNET ONLY");

    let signer = Signer::from_private_key(creds.private_key.expose(), creds.network)
        .expect("the demo account's PRIVATE_KEY must be a valid secp256k1 key");
    let master = creds.account_address.clone().unwrap_or_else(|| signer.address().to_string());
    let transport = seed_transport(creds.network);
    // The crate's test kept rows name `BTC` and `PURR/USDC` (decision 0290); the grid and the ids are the testnet's.
    hold_kept_rows();
    let instruments = Arc::new(HyperliquidInstruments::load(&transport, false).expect("meta"));
    let listed = |symbol: &str| instruments.symbology().by_symbol(symbol).cloned();
    let (Some(perpetual), Some(pair)) = (listed(PERPETUAL), listed(PAIR)) else {
        println!("SKIP: hyperliquid testnet does not list {PERPETUAL} and {PAIR}, nothing is sent");
        return;
    };

    // -- the account's own word: it decides which wallet is the perpetual's collateral. Read, never written --
    let mode = match transport.info(&json!({ "type": "userAbstraction", "user": master })) {
        Ok(Value::String(word)) => word,
        other => {
            println!(
                "SKIP: hyperliquid testnet userAbstraction was not readable ({other:?}), nothing is sent"
            );
            return;
        }
    };
    println!("MEASURED userAbstraction: {mode}");
    captured("user_abstraction", &json!(mode));
    let unified = matches!(mode.as_str(), "unifiedAccount" | "portfolioMargin");

    let (events, mut rx) = event_channel(1024);
    let client = vike_hyperliquid::execution::client::spawn(
        signer,
        master.clone(),
        Arc::clone(&instruments),
        events,
        None,
        None,
        seed_execution_urls(creds.network),
        table(),
    );
    // Declared before anything is sent, so it is dropped last: whatever a later line leaves open is undone.
    let mut run = BesidePerpetual {
        client,
        transport: seed_transport(creds.network),
        master: master.clone(),
        perpetual,
        pair,
        coin_before: 0.0,
        sent: Vec::new(),
        unified,
        proven: RefCell::default(),
    };
    let mount = |class: AssetClass, symbol: &str| {
        ReconcileClientHyperliquid::new(
            seed_transport(creds.network),
            master.clone(),
            class,
            table(),
        )
        .with_instruments(SharedInstruments::new(Arc::clone(&instruments)))
        .with_mounted_symbol(symbol)
    };
    let bridge = [
        ("perpetual", mount(AssetClass::CryptoPerp, PERPETUAL)),
        ("spot", mount(AssetClass::CryptoSpot, PAIR)),
    ];
    let mut pull: Pull = Box::new(move || rx.try_recv().ok());
    let mut seen: Vec<Event> = Vec::new();
    let started = Instant::now();
    let started_ms = now_ms();
    std::thread::sleep(Duration::from_secs(4)); // the user-data socket settles

    // -- A: flat. The run measures its own orders, so it starts with neither instrument open or resting --
    let (spot_a, perpetual_a) = snapshot(&run, &bridge, "a_flat", |_, _| true);
    run.coin_before = number(&wallet_row(&spot_a, &run.pair.base)["total"]);
    let orders = run.info("frontendOpenOrders").expect("frontendOpenOrders");
    let resting = orders
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["coin"] == run.perpetual.coin.as_str() || o["coin"] == run.pair.coin.as_str())
        .count();
    let held = position_size(&perpetual_a, &run.perpetual.coin);
    if held != 0.0 || resting != 0 {
        println!(
            "SKIP: hyperliquid testnet account is not flat ({PERPETUAL} position {held}, {resting} resting orders \
             on {PERPETUAL} or {PAIR}), nothing is sent"
        );
        return;
    }
    let others = perpetual_a["assetPositions"].as_array().map_or(0, Vec::len);
    println!("MEASURED other open perpetual positions on the account: {others}");

    let mids = run.transport.info(&json!({ "type": "allMids" })).expect("allMids");
    let (perpetual_mid, pair_mid) =
        (number(&mids[run.perpetual.coin.as_str()]), number(&mids[run.pair.coin.as_str()]));
    if perpetual_mid <= 0.0
        || !book_is_inside_the_band(&run.transport, &run.perpetual.coin, perpetual_mid)
    {
        println!(
            "SKIP: hyperliquid testnet {PERPETUAL} book is outside the market band, nothing is sent"
        );
        return;
    }
    let usdc = wallet_row(&spot_a, vike_model::USDC);
    let spot_free = number(&usdc["total"]) - number(&usdc["hold"]);
    // A unified account pays both legs from the spot wallet's USDC; any other pays the perpetual from its own wallet.
    let perpetual_free = if unified { spot_free } else { number(&perpetual_a["withdrawable"]) };
    if perpetual_free < LEG_FREE_USDC_FLOOR {
        println!(
            "SKIP: hyperliquid testnet account ({mode}) has {perpetual_free} free USDC for the perpetual leg, under \
             {LEG_FREE_USDC_FLOOR} (spot wallet free {spot_free}, perp wallet withdrawable {}), nothing is sent",
            number(&perpetual_a["withdrawable"])
        );
        return;
    }
    let spot_left = if unified { spot_free - LEG_FREE_USDC_FLOOR } else { spot_free };
    let spot_leg = if spot_left < LEG_FREE_USDC_FLOOR {
        println!(
            "SKIP: hyperliquid testnet spot leg: the spot wallet ({mode}) has {spot_left} free USDC for it, under \
             {LEG_FREE_USDC_FLOOR}; only the perpetual half runs"
        );
        false
    } else if pair_mid <= 0.0 || !book_is_inside_the_band(&run.transport, &run.pair.coin, pair_mid)
    {
        println!(
            "SKIP: hyperliquid testnet spot leg: the {PAIR} book is outside the market band; only the perpetual \
             half runs"
        );
        false
    } else {
        true
    };

    // -- B: the smallest perpetual position (just over the venue's minimum, at market) --
    let step = 10f64.powi(-(run.perpetual.sz_decimals as i32));
    let entry = market(PERPETUAL, "po", 1, (ORDER_USD / perpetual_mid / step).ceil() * step, false);
    run.send(&entry);
    ended(&mut pull, &mut seen, started, &entry);
    let has_position = |_: &Value, p: &Value| position_size(p, &run.perpetual.coin) != 0.0;
    let (_, perpetual_b) = snapshot(&run, &bridge, "b_perpetual", has_position);
    if position_size(&perpetual_b, &run.perpetual.coin) == 0.0 {
        println!(
            "SKIP: hyperliquid testnet did not fill the perpetual order, nothing else is sent"
        );
        return;
    }
    // the same book five seconds on: what moved is the mark
    std::thread::sleep(Duration::from_secs(5));
    snapshot(&run, &bridge, "b_perpetual_later", |_, _| true);

    // -- C: a few lots of the coin, bought with USDC at market. One lot more than the minimum: the venue takes
    //    the commission in the coin, so the sale is one lot short of the buy and must still clear the minimum --
    if spot_leg {
        let lot = run.lot();
        let buy = market(PAIR, "sb", 1, ((ORDER_USD / pair_mid / lot).ceil() + 1.0) * lot, false);
        run.send(&buy);
        ended(&mut pull, &mut seen, started, &buy);
        let before = run.coin_before;
        let has_coin =
            |s: &Value, _: &Value| number(&wallet_row(s, &run.pair.base)["total"]) > before;
        let (spot_c, _) = snapshot(&run, &bridge, "c_perpetual_and_coin", has_coin);
        if number(&wallet_row(&spot_c, &run.pair.base)["total"]) <= before {
            println!(
                "SKIP: hyperliquid testnet did not fill the spot order; only the perpetual half was read"
            );
        }
        // what the spot mount's position read (the reconcile report) says of the holding
        match bridge[1].1.fetch_position_status_reports() {
            Ok(rows) => {
                for row in rows.iter().filter(|row| row.symbol == PAIR) {
                    println!(
                        "MEASURED spot mount position report: {} qty {} price {}",
                        row.symbol, row.qty, row.average_price
                    );
                }
            }
            Err(e) => println!("MEASURED spot mount position report: refused {e}"),
        }
        if let Some(sell) = run.sell_coin() {
            ended(&mut pull, &mut seen, started, &sell);
        }
    }

    // -- D: flat again --
    if let Some(close) = run.close_perpetual() {
        ended(&mut pull, &mut seen, started, &close);
    }
    let flat = |_: &Value, p: &Value| position_size(p, &run.perpetual.coin) == 0.0;
    let (spot_d, perpetual_d) = snapshot(&run, &bridge, "d_flat", flat);

    // The run's own fills as the venue lists them, for the reader of this log only: never `CAPTURED` (module doc).
    let fills = run
        .transport
        .info(&json!({ "type": "userFillsByTime", "user": run.master, "startTime": started_ms }))
        .expect("userFillsByTime");
    for fill in fills.as_array().into_iter().flatten() {
        if fill["coin"] == run.perpetual.coin.as_str() || fill["coin"] == run.pair.coin.as_str() {
            println!(
                "MEASURED fill: {} {} sz {} px {} commission {} {} closedPnl {}",
                fill["coin"],
                fill["dir"],
                fill["sz"],
                fill["px"],
                fill["fee"],
                fill["feeToken"],
                fill["closedPnl"]
            );
        }
    }

    let left = number(&wallet_row(&spot_d, &run.pair.base)["total"]) - run.coin_before;
    println!("MEASURED coin left in the spot wallet over what it held before: {left}");
    assert_eq!(
        position_size(&perpetual_d, &run.perpetual.coin),
        0.0,
        "the run must end with no {PERPETUAL} position"
    );
    assert!(
        (0.0..run.lot()).contains(&(left + 1e-9)),
        "under one lot of the coin may stay, {left} did"
    );
    assert!(run.resting().expect("frontendOpenOrders").is_empty(), "no order of the run may rest");
    println!(
        "hyperliquid spot-beside-perpetual read done: both wallets read flat, with the perpetual, with the coin, flat"
    );
    if unified {
        let proven = run.proven.borrow();
        assert!(
            proven.iter().any(|name| name.contains("perpetual")),
            "no read with the perpetual open proved the bridge's figure, only {proven:?}"
        );
        assert!(
            proven.iter().any(|name| name == "d_flat"),
            "the flat read after the run did not prove the bridge's figure, only {proven:?}"
        );
        println!(
            "hyperliquid unified balance figure proven against the venue for both mounts at: {}",
            proven.join(", ")
        );
    }
}

/// The READ-ONLY half: the account's word, both wallets, its resting orders and its last day of ledger moves
/// (deposits, transfers, the venue's own conversions), as they stand. It sends nothing: the look at the testnet
/// account after a run, a killed one above all.
#[test]
#[ignore = "network + TESTNET creds: READ-ONLY, sends nothing, run manually (see the module doc)"]
fn hyperliquid_both_wallets_as_they_stand() {
    vike_log::test_init();
    let Some(creds) = demo_credentials() else { return };
    assert_eq!(creds.network, VenueNetwork::Testnet, "this smoke reads the TESTNET account only");
    let signer = Signer::from_private_key(creds.private_key.expose(), creds.network)
        .expect("the demo account's PRIVATE_KEY must be a valid secp256k1 key");
    let master = creds.account_address.clone().unwrap_or_else(|| signer.address().to_string());
    let transport = seed_transport(creds.network);
    // `MEASURED`, not `CAPTURED`: an order or a ledger row is no fixture row (module doc).
    let read = |name: &str, body: Value| match transport.info(&body) {
        Ok(mut answer) => {
            blank_addresses(&mut answer);
            println!("MEASURED {name}: {answer}");
        }
        Err(e) => println!("MEASURED {name}: refused {e}"),
    };
    read("user_abstraction", json!({ "type": "userAbstraction", "user": master }));
    read("now_spot", json!({ "type": "spotClearinghouseState", "user": master }));
    read("now_perpetual", json!({ "type": "clearinghouseState", "user": master }));
    read("now_open_orders", json!({ "type": "frontendOpenOrders", "user": master }));
    let since = now_ms() - 86_400_000;
    read(
        "now_ledger",
        json!({ "type": "userNonFundingLedgerUpdates", "user": master, "startTime": since }),
    );
}

/// An address inside a sentence is blanked like a bare one; a short `0x` number is not an address and stays.
#[test]
fn an_address_inside_a_refusal_is_blanked() {
    let address = format!("0x{}", "ab12".repeat(10));
    let hash = format!("0x{}", "f0".repeat(32));
    assert_eq!(
        blank_in_text(&format!("Must deposit. User: {address}, tx {hash}; chain 0x66eee")),
        "Must deposit. User: [redacted:0x40], tx [redacted:0x64]; chain 0x66eee"
    );
    let mut bare = json!({ "user": address, "list": [address] });
    blank_addresses(&mut bare);
    assert_eq!(bare, json!({ "user": "[redacted:0x40]", "list": ["[redacted:0x40]"] }));
}

/// The USDC the two-wallet step gives the perp wallet: over [`LEG_FREE_USDC_FLOOR`], so the perpetual leg runs.
const PERP_WALLET_USDC: f64 = 30.0;

/// `agentSetAbstraction` (the venue's API page, "Set User Abstraction, agent"): an L1 action, so the key the account
/// trades with sets its master's mode, the master's own key or an approved agent's. `abstraction` is `i` (`disabled`:
/// two wallets), `u` (`unifiedAccount`) or `p` (`portfolioMargin`). The test holds it, not the product, which writes no
/// mode. ⚠ Field order is the signature (the msgpack the venue hashes): `type`, then `abstraction`.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ModeAction {
    AgentSetAbstraction { abstraction: &'static str },
}

/// The testnet account a mode step writes, and the reads each step prints.
struct ModeRun {
    signer: Signer,
    master: String,
    transport: HyperliquidTransport,
    /// Whether the key is the master's own: only that key moves USDC between the wallets (a user-signed action
    /// applies to the SIGNER's account: `vike_hyperliquid::account::user_signed::transfer`'s module doc).
    master_key: bool,
}

impl ModeRun {
    /// The demo account's key and its role as the venue states it (`userRole`); `None` without credentials.
    fn open() -> Option<Self> {
        let creds = demo_credentials()?;
        assert_eq!(
            creds.network,
            VenueNetwork::Testnet,
            "a mode step writes the account: TESTNET ONLY"
        );
        let signer = Signer::from_private_key(creds.private_key.expose(), creds.network)
            .expect("the demo account's PRIVATE_KEY must be a valid secp256k1 key");
        let master = creds.account_address.clone().unwrap_or_else(|| signer.address().to_string());
        let transport = seed_transport(creds.network);
        let role = transport
            .info(&json!({ "type": "userRole", "user": signer.address() }))
            .expect("userRole");
        let master_key = signer.address().eq_ignore_ascii_case(&master);
        println!("MEASURED key: userRole {}, the master's own key: {master_key}", role["role"]);
        Some(Self { signer, master, transport, master_key })
    }

    /// The account row and the network, printed, and refused unless the demo tier on the testnet: before EVERY write.
    fn checked(&self) {
        let Some(row) = vike_secrets::smoke_directory()
            .account_row("hyperliquid", &AccountLabel::Default, AccountTier::Demo)
            .cloned()
        else {
            panic!("no active default hyperliquid demo account: nothing is written");
        };
        println!(
            "MEASURED account: hyperliquid #{} tier {:?}, network {:?}",
            row.id,
            row.tier,
            self.signer.network()
        );
        assert_eq!(row.tier, AccountTier::Demo, "a mode step writes the account: DEMO ONLY");
        assert_eq!(
            self.signer.network(),
            VenueNetwork::Testnet,
            "a mode step writes the TESTNET only"
        );
    }

    /// The account's word (`userAbstraction`).
    fn mode(&self) -> String {
        match self.transport.info(&json!({ "type": "userAbstraction", "user": self.master })) {
            Ok(Value::String(word)) => word,
            other => panic!("userAbstraction was not readable: {other:?}"),
        }
    }

    /// Both wallets, each `CAPTURED` under `name` (scrubbed: [`blank_addresses`]), the spot one first.
    fn wallets(&self, name: &str) -> (Value, Value) {
        let read = |kind: &str| {
            self.transport.info(&json!({ "type": kind, "user": self.master })).expect(kind)
        };
        let (spot, perpetual) = (read("spotClearinghouseState"), read("clearinghouseState"));
        captured(&format!("{name}_spot"), &spot);
        captured(&format!("{name}_perpetual"), &perpetual);
        let usdc = wallet_row(&spot, vike_model::USDC);
        println!(
            "MEASURED {name}: spot USDC total {} hold {}, perp accountValue {} withdrawable {}",
            usdc["total"],
            usdc["hold"],
            perpetual["marginSummary"]["accountValue"],
            perpetual["withdrawable"]
        );
        (spot, perpetual)
    }

    /// Writes the mode once ([`ModeAction`], `code`) and `CAPTURES` the venue's answer, then reads the word until it
    /// is one of `want` (ten seconds at most). Returns the answer and the word read last.
    fn set_mode(&self, code: &'static str, want: &[&str]) -> (Value, String) {
        self.checked();
        let action = ModeAction::AgentSetAbstraction { abstraction: code };
        let nonce = vike_model::time::clock::now_ms_u64();
        let signature = self.signer.sign_l1_action(&action, nonce, None, None);
        let body = json!({
            "action": serde_json::to_value(&action).expect("the action serializes"),
            "nonce": nonce,
            "signature": serde_json::to_value(&signature).expect("the signature serializes"),
        });
        let (status, reply) =
            post_testnet_exchange(&serde_json::to_vec(&body).expect("the envelope serializes"));
        let answer: Value = serde_json::from_str(&reply).unwrap_or_else(|_| json!(reply));
        captured(&format!("set_abstraction_{code}"), &json!({ "http": status, "answer": answer }));
        let deadline = Instant::now() + Duration::from_secs(10);
        let word = loop {
            let word = self.mode();
            if want.contains(&word.as_str()) || Instant::now() >= deadline {
                break word;
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        captured(&format!("user_abstraction_after_{code}"), &json!(word));
        (answer, word)
    }

    /// Moves `amount` USDC between the wallets (`to_perp`: spot → perp) once, and `CAPTURES` the answer. `false`
    /// when it was not done: an agent's key (a `SKIP:` line: the venue would apply it to the agent), or a refusal.
    fn transfer(&self, amount: f64, to_perp: bool) -> bool {
        if !self.master_key {
            println!("SKIP: the key is an agent's, so no USDC moves between the wallets");
            return false;
        }
        self.checked();
        let answer = transfer::usd_class_transfer(
            &self.transport,
            &self.signer,
            amount,
            to_perp,
            self.signer.network(),
        )
        .unwrap_or_else(|e| json!({ "refused": e.to_string() }));
        let way = if to_perp { "to_perp" } else { "to_spot" };
        captured(
            &format!("usd_class_transfer_{way}"),
            &json!({ "amount": amount, "answer": answer }),
        );
        answer["status"] == "ok"
    }
}

/// Whether the word is a mode whose perp collateral is the spot USDC (the bridge's `parse_abstraction`): such an
/// account has no perp wallet of its own to empty.
fn one_pool(word: &str) -> bool {
    matches!(word, "unifiedAccount" | "portfolioMargin")
}

/// MODE STEP 1, two wallets: the account to `disabled` ([`ModeAction`] `i`), then the perp wallet given
/// [`PERP_WALLET_USDC`] from the spot wallet, so the measurement above runs both legs in the `default` row.
#[test]
#[ignore = "network + TESTNET creds: WRITES the testnet account's mode (two wallets) and moves USDC into its perp wallet, run manually (see the module doc)"]
fn hyperliquid_account_mode_two_wallets() {
    vike_log::test_init();
    let Some(run) = ModeRun::open() else { return };
    let before = run.mode();
    captured("user_abstraction_before", &json!(before));
    run.wallets("before_two_wallets");
    let (_, word) = run.set_mode("i", &["disabled", "default"]);
    let (_, perpetual) = run.wallets("two_wallets_switched");
    if number(&perpetual["withdrawable"]) < LEG_FREE_USDC_FLOOR
        && run.transfer(PERP_WALLET_USDC, true)
    {
        run.wallets("two_wallets_funded");
    }
    assert!(
        !one_pool(&word),
        "the account must read two wallets after the switch, it reads {word}"
    );
}

/// MODE STEP 2, portfolio margin: the perp wallet's USDC moved back to spot (the split as it was before step 1),
/// then the account to `portfolioMargin` ([`ModeAction`] `p`). Either answer is the measurement: a refusal is
/// `CAPTURED` verbatim, an acceptance is then measured by the run above in that mode.
#[test]
#[ignore = "network + TESTNET creds: WRITES the testnet account's mode (portfolio margin, if the venue takes it) and moves its perp wallet's USDC to spot, run manually (see the module doc)"]
fn hyperliquid_account_mode_portfolio_margin() {
    vike_log::test_init();
    let Some(run) = ModeRun::open() else { return };
    let before = run.mode();
    captured("user_abstraction_before_portfolio_margin", &json!(before));
    let (_, perpetual) = run.wallets("before_portfolio_margin");
    let free = number(&perpetual["withdrawable"]);
    if !one_pool(&before) && free > 0.0 && run.transfer(free, false) {
        run.wallets("perp_wallet_emptied");
    }
    let (mut answer, word) = run.set_mode("p", &["portfolioMargin"]);
    run.wallets("portfolio_margin_switched");
    blank_addresses(&mut answer);
    println!(
        "MEASURED portfolioMargin: taken {}, the venue answered {answer}",
        word == "portfolioMargin"
    );
}

/// MODE STEP 3, put back: the perp wallet's USDC moved back to spot when the account still has two wallets, then
/// the account to `unifiedAccount` ([`ModeAction`] `u`, sent even when it reads so: the control), and both wallets
/// read to prove it.
#[test]
#[ignore = "network + TESTNET creds: WRITES the testnet account's mode back to unifiedAccount and moves its perp wallet's USDC to spot, run manually (see the module doc)"]
fn hyperliquid_account_mode_unified_again() {
    vike_log::test_init();
    let Some(run) = ModeRun::open() else { return };
    let before = run.mode();
    captured("user_abstraction_before_unified_again", &json!(before));
    let (_, perpetual) = run.wallets("before_unified_again");
    let free = number(&perpetual["withdrawable"]);
    if !one_pool(&before) && free > 0.0 {
        run.transfer(free, false);
    }
    // Written even when the account reads unified already: the venue's answer then says whether this key's mode
    // write reaches the account at all, the control for a refused transition.
    run.set_mode("u", &["unifiedAccount"]);
    let (_, perpetual) = run.wallets("unified_again");
    let word = run.mode();
    captured("user_abstraction_unified_again", &json!(word));
    assert_eq!(word, "unifiedAccount", "the account must read unifiedAccount again");
    assert_eq!(
        number(&perpetual["marginSummary"]["accountValue"]),
        0.0,
        "the perp wallet must hold nothing of its own again"
    );
}
