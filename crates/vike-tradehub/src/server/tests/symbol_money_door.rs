//! The two per-symbol MONEY facts the control door carries into an admission, driven through the ONE
//! acceptance path into a REAL core (`accept_command` over `admits_any_symbol`'s `Node`):
//!
//! * **the symbol's own leverage** (decision 0182's per-symbol twin). The daemon's commit makes the venue
//!   hold the account's figure for the symbol and reports the figure it SAW; the door restates the
//!   admission with `initial_margin_requirement = 1 / figure` ahead of the order, so the engine margins the symbol at
//!   the leverage the venue holds. Nothing confirmed, nothing restated.
//!
//! The observable is `PositionView::leverage` (`1 / initial_margin_for(symbol)`) of the position the order's fill opens.
//!
//! * **a symbol quoted in another currency than the account's** (decision 0183, phase 1). The facts carry the
//!   quote currency and a rate (account-currency units per ONE unit of it); the door admits the symbol only for
//!   an account the rule opens (OANDA, `demo`, an account-wide ceiling armed) and only with a usable rate, and
//!   the engine then books it in the account's currency: EURGBP's notional is pounds times 1.35, and a USDJPY
//!   unit closed 0.10 above its entry realizes `10,000 / 150.10`, not 10,000. The observables are the published
//!   block's contract value, rate table and realized PnL.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use vike_gatewayhub_client::trade::SymbolPropertiesRequestError;
use vike_model::Venue;

use vike_execution::SymbolAdmission;
use vike_model::{AccountTier, SymbolGrid};
use vike_tradehub_client::wire::CommandWire;

use super::admits_any_symbol::{Node, limit, sell_to_close, wait_until};
use crate::server::control::{ControlLimits, ControlLimitsConfig};
use crate::server::symbol_admission::{
    AccountReadiness, SymbolAdmitter,
    plan::{SymbolPlan, plan_submit_symbol},
    sizing::foreign_contract_value,
};

/// A facts source scripted at the seam these tests are about: what the daemon's COMMIT confirms, symbol
/// by symbol. It keeps the last commit's figure and stamps it on every answer, as `TradeLeaseRegistry` does.
struct Source {
    /// The leverage the scripted daemon confirms at a commit, by symbol (absent: confirms nothing).
    confirms: Mutex<HashMap<String, f64>>,
    /// The figure the last commit left, by symbol.
    kept: Mutex<HashMap<String, f64>>,
    /// Every commit, in order.
    commits: Mutex<Vec<String>>,
    /// Whether `refresh` hands out a fresh answer (a stale admission) on the next ask.
    refresh_due: AtomicBool,
    /// The symbols the daemon quotes in another currency than the account's: `(currency, rate)` where the
    /// rate is account-currency units per ONE unit of that currency.
    quoted: Mutex<HashMap<String, (&'static str, f64)>>,
    /// The moment the rate was asked, on the engine's clock (the harness core counts up from 0).
    as_of_ms: AtomicI64,
    /// Whether the account runs with an account-wide exposure ceiling.
    capped: bool,
}

impl Source {
    fn confirming(figures: &[(&str, f64)]) -> Self {
        Source {
            confirms: Mutex::new(figures.iter().map(|(s, x)| ((*s).to_string(), *x)).collect()),
            kept: Mutex::new(HashMap::new()),
            commits: Mutex::new(Vec::new()),
            refresh_due: AtomicBool::new(false),
            quoted: Mutex::new(HashMap::new()),
            as_of_ms: AtomicI64::new(0),
            capped: true,
        }
    }

    /// A source whose daemon quotes `symbol` in `currency` at `rate` account units per one unit of it.
    fn quoting(self, symbol: &str, currency: &'static str, rate: f64) -> Self {
        self.quoted.lock().unwrap().insert(symbol.to_string(), (currency, rate));
        self
    }

    fn uncapped(mut self) -> Self {
        self.capped = false;
        self
    }

    /// The daemon now states `rate` for `symbol`, asked at `as_of_ms` on the engine's clock.
    fn reprice(&self, symbol: &str, rate: f64, as_of_ms: i64) {
        if let Some(row) = self.quoted.lock().unwrap().get_mut(symbol) {
            row.1 = rate;
        }
        self.as_of_ms.store(as_of_ms, Ordering::SeqCst);
        self.refresh_due.store(true, Ordering::SeqCst);
    }

    fn commits(&self) -> Vec<String> {
        self.commits.lock().unwrap().clone()
    }

    fn looked_up(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> SymbolAdmission {
        let quoted = self.quoted.lock().unwrap().get(symbol).copied();
        SymbolAdmission {
            route_key,
            symbol: symbol.into(),
            grid: SymbolGrid {
                tick_size: Some(0.01),
                lot_size: Some(0.001),
                ..SymbolGrid::default()
            },
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: quoted.and_then(|(currency, _)| vike_model::Asset::from_word(currency)),
            quote_rate: quoted.map(|(_, rate)| rate),
            rate_as_of_ms: quoted.map(|_| self.as_of_ms.load(Ordering::SeqCst)),
            initial_margin_requirement: self.kept.lock().unwrap().get(symbol).map(|x| 1.0 / x),
            release: false,
            margin_mode: None,
        }
    }
}

impl SymbolAdmitter for Source {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        Ok(self.looked_up(route_key, symbol))
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(3000.0))
    }
    fn refresh(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Option<SymbolAdmission> {
        self.refresh_due.swap(false, Ordering::SeqCst).then(|| self.looked_up(route_key, symbol))
    }
    fn admitted(&self, _: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        self.commits.lock().unwrap().push(symbol.to_string());
        let figure = self.confirms.lock().unwrap().get(symbol).copied();
        let mut kept = self.kept.lock().unwrap();
        match figure {
            Some(x) => {
                kept.insert(symbol.to_string(), x);
            }
            None => {
                kept.remove(symbol);
            }
        }
    }
    fn confirmed_leverage(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Option<f64> {
        self.kept.lock().unwrap().get(symbol).copied()
    }
}

impl AccountReadiness for Source {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
    fn exposure_cap_armed(&self, _: vike_model::accounts::account_keys::AccountRef) -> bool {
        self.capped
    }
}

/// The published leverage (`1 / initial_margin`) of the position in `symbol`, once there is one.
fn leverage_of(node: &Node, symbol: &str) -> Option<f64> {
    node.core
        .snapshot_cell()
        .load()
        .portfolio
        .venues
        .first()?
        .positions
        .iter()
        .find(|p| p.symbol == symbol)
        .map(|p| p.leverage)
}

/// **The headline.** The account's engine margins at 1x (the mount's "no leverage unless asked"); the
/// venue holds ETHUSDT at 10x for the account, which the daemon's commit confirmed: the position the
/// order opens is held at 10x, and the mounted symbol is untouched.
#[test]
fn a_symbol_the_venue_holds_at_the_accounts_leverage_is_margined_at_it() {
    let facts = Source::confirming(&[("ETHUSDT", 10.0)]);
    let mut node = Node::start_margined(Venue::Bybit, "BTCUSDT", AccountTier::Demo, 1.0);
    node.send(limit("lev-1", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("accepted");
    wait_until("ETHUSDT's position at its own margin rate", || {
        leverage_of(&node, "ETHUSDT") == Some(10.0)
    });
    assert_eq!(facts.commits(), ["ETHUSDT"], "one commit: the admission the order rode");
    node.core.shutdown_and_join();
}

/// **Nothing confirmed, nothing restated**: the daemon confirmed no figure (a spot symbol, a refusal at the
/// venue, an older daemon), so the symbol is admitted exactly as before and margined at the engine-wide
/// rate. Here the engine-wide rate is 1/2, so the position reads 2x, not any perp figure.
#[test]
fn a_symbol_with_no_confirmed_leverage_keeps_the_engine_wide_rate() {
    let facts = Source::confirming(&[]);
    let mut node = Node::start_margined(Venue::Bybit, "BTCUSDT", AccountTier::Demo, 0.5);
    node.send(limit("lev-2", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("accepted");
    wait_until("ETHUSDT's position", || leverage_of(&node, "ETHUSDT").is_some());
    assert_eq!(leverage_of(&node, "ETHUSDT"), Some(2.0), "1 / the engine-wide 0.5");
    assert_eq!(facts.commits(), ["ETHUSDT"]);
    node.core.shutdown_and_join();
}

/// **A later commit that confirms another figure replaces the symbol's row.** The first order admits the
/// symbol at 10x; the venue is later read holding 5x, and the next order's refresh (which carries the figure
/// the earlier commit left, 10x) is followed by the restatement of what the new commit confirmed: 5x.
#[test]
fn a_later_commit_with_another_figure_replaces_the_symbols_margin_rate() {
    let facts = Source::confirming(&[("ETHUSDT", 10.0)]);
    let mut node = Node::start_margined(Venue::Bybit, "BTCUSDT", AccountTier::Demo, 1.0);
    node.send(limit("lev-3a", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("first");
    wait_until("the 10x position", || leverage_of(&node, "ETHUSDT") == Some(10.0));
    let cell = node.core.snapshot_cell();
    wait_until("the admission to publish", || {
        cell.load().portfolio.venues.first().is_some_and(|b| b.trades("ETHUSDT"))
    });

    facts.confirms.lock().unwrap().insert("ETHUSDT".into(), 5.0);
    facts.refresh_due.store(true, Ordering::SeqCst);
    node.send(limit("lev-3b", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("second");
    wait_until("the position at the new figure", || leverage_of(&node, "ETHUSDT") == Some(5.0));
    assert_eq!(facts.commits(), ["ETHUSDT", "ETHUSDT"], "the refresh was committed again");
    node.core.shutdown_and_join();
}

/// **A symbol the engine already trades, with nothing stale, sends nothing and commits nothing**: the
/// second order on an admitted symbol does not restate (no admission rides it), so the row stays.
#[test]
fn an_order_on_an_admitted_symbol_with_nothing_due_restates_nothing() {
    let facts = Source::confirming(&[("ETHUSDT", 10.0)]);
    let mut node = Node::start_margined(Venue::Bybit, "BTCUSDT", AccountTier::Demo, 1.0);
    node.send(limit("lev-4a", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("first");
    wait_until("the 10x position", || leverage_of(&node, "ETHUSDT") == Some(10.0));
    let cell = node.core.snapshot_cell();
    wait_until("the admission to publish", || {
        cell.load().portfolio.venues.first().is_some_and(|b| b.trades("ETHUSDT"))
    });
    node.send(limit("lev-4b", "bybit", "ETHUSDT", 1.0, 3001.0), Some(&facts)).expect("second");
    node.venue_saw("lev-4b");
    assert_eq!(facts.commits(), ["ETHUSDT"], "no second commit");
    assert_eq!(leverage_of(&node, "ETHUSDT"), Some(10.0));
    node.core.shutdown_and_join();
}

// ---- a symbol quoted in another currency than the account's ----------------------------------------------

/// The one published block of the node's engine.
fn block(node: &Node) -> vike_execution::VenueBlock {
    node.blocks().remove(0)
}

/// A block of a published roster: `venue` mounted on `symbol`, at `tier`.
fn engine_at(venue: &str, symbol: &str, tier: AccountTier) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(venue),
        symbol: symbol.into(),
        tier: Some(tier),
        ..Default::default()
    }
}

/// **EURGBP on a USD account is booked in DOLLARS.** The venue quotes it in pounds, and a pound is worth MORE
/// than a dollar (`1.35`): 100,000 euros at 0.85 is 85,000 pounds, 114,750 dollars, where the single-currency
/// engine read 85,000 "dollars" (1.35x LOW). The door admits it with the quote currency and the rate, the
/// engine's published contract value is the unit times the rate, and the rate table says which rate that was.
#[test]
fn a_cross_is_booked_in_the_accounts_currency_not_the_quote_currency() {
    let facts = Source::confirming(&[]).quoting("EURGBP", "GBP", 1.35);
    let mut node = Node::start_anchored(Venue::Oanda, "EURUSD", AccountTier::Demo, "USD");
    node.send(limit("fx-1", "oanda", "EURGBP", 100_000.0, 0.85), Some(&facts)).expect("accepted");
    node.venue_saw("fx-1");
    wait_until("the admission to publish", || node.blocks().iter().any(|b| b.trades("EURGBP")));
    let published = block(&node);
    let notional = published.contract_value_of("EURGBP").order_notional(100_000.0, 0.85);
    assert!((notional - 114_750.0).abs() < 1e-6, "{notional}: 85,000 pounds at 1.35 dollars each");
    let [row] = &published.quote_rates[..] else { panic!("one rate: {:?}", published.quote_rates) };
    assert_eq!(row.currency, "GBP");
    assert_eq!((row.rate, row.stale), (1.35, false));
    assert!(!published.quote_rates_stale());
    assert!(
        published.contract_value_of("EURUSD").is_default(),
        "the mounted pair, quoted in dollars, is untouched"
    );
    node.core.shutdown_and_join();
}

/// **A USDJPY unit closed 0.10 above its entry realizes 66.62 dollars, not 10,000.** A yen is a FRACTION of a
/// dollar (`1/150`, never `150`): the position opens at 100,000 dollars of notional (not 15,000,000), and the
/// close, which asks the door for no rate, books `10,000 / 150.10` at the rate in force when it folds: what the rate
/// timer last gave the engine. The same fill in the single-currency engine books 10,000 "dollars".
#[test]
fn a_usdjpy_unit_closed_ten_pips_up_realizes_66_dollars_not_10000() {
    let realized = usdjpy_unit_closed_ten_pips_up_on("oanda");
    assert!((realized - 66.622).abs() < 1e-3, "{realized}");
}

/// A USDJPY unit (100,000) opened at 150.00 and closed at 150.10 on a USD account of `venue` mounted on
/// EURUSD: the open is booked in DOLLARS, the rate timer renews the rate, the close asks the door for none, and the
/// realized PnL comes back (asserted nowhere near the 10,000 the unconverted engine books).
fn usdjpy_unit_closed_ten_pips_up_on(venue: &'static str) -> f64 {
    let facts = Source::confirming(&[]).quoting("USDJPY", "JPY", 1.0 / 150.0);
    let mut node = Node::start_anchored(
        vike_model::Venue::from_word(venue).expect("a venue word"),
        "EURUSD",
        AccountTier::Demo,
        "USD",
    );
    node.send(limit("jpy-open", venue, "USDJPY", 100_000.0, 150.0), Some(&facts)).expect("opened");
    node.venue_saw("jpy-open");
    wait_until("the position", || {
        block(&node).positions.iter().any(|p| p.symbol == "USDJPY" && p.size == 100_000.0)
    });
    let notional = block(&node).contract_value_of("USDJPY").order_notional(100_000.0, 150.0);
    assert!((notional - 100_000.0).abs() < 1e-6, "{notional}: dollars, not 15,000,000 yen");

    // The rate timer renews a held position's rate; the close asks the door for nothing and folds at it.
    facts.reprice("USDJPY", 1.0 / 150.10, 10);
    let timer =
        facts.admission(vike_execution::testing::account_key(venue), "USDJPY").expect("the row");
    node.core.send_command(vike_execution::Command::AdmitSymbol(Box::new(timer)));
    node.send(sell_to_close("jpy-close", venue, "USDJPY", 100_000.0, 150.10), Some(&facts))
        .expect("closed");
    node.venue_saw("jpy-close");
    let want = 10_000.0 / 150.10;
    wait_until("the realized PnL", || (block(&node).realized_pnl - want).abs() < 1e-6);
    let realized = block(&node).realized_pnl;
    assert!(realized < 100.0, "nowhere near the 10,000 the unconverted engine books");
    node.core.shutdown_and_join();
    realized
}

/// **cTrader books the same two goldens through the same core** (decision 0183, phase 1; the facts are scripted
/// docs-shaped, as the gatewayhub's cTrader rate would state them, `crate::quote_rate`): EURGBP on a USD
/// account is 114,750 dollars of notional (a pound is worth MORE than a dollar), and a USDJPY unit closed 0.10
/// above its entry realizes `10,000 / 150.10` = 66.62 dollars (a yen is a FRACTION of one), not 10,000.
#[test]
fn ctrader_books_a_pound_cross_and_a_yen_pair_in_the_accounts_currency() {
    let facts = Source::confirming(&[]).quoting("EURGBP", "GBP", 1.35).quoting(
        "USDJPY",
        "JPY",
        1.0 / 150.0,
    );
    let mut node = Node::start_anchored(Venue::Ctrader, "EURUSD", AccountTier::Demo, "USD");
    node.send(limit("ct-gbp", "ctrader", "EURGBP", 100_000.0, 0.85), Some(&facts))
        .expect("accepted");
    node.venue_saw("ct-gbp");
    wait_until("the admission to publish", || node.blocks().iter().any(|b| b.trades("EURGBP")));
    let notional = block(&node).contract_value_of("EURGBP").order_notional(100_000.0, 0.85);
    assert!((notional - 114_750.0).abs() < 1e-6, "{notional}: 85,000 pounds at 1.35 dollars each");

    node.send(limit("ct-jpy-open", "ctrader", "USDJPY", 100_000.0, 150.0), Some(&facts))
        .expect("opened");
    node.venue_saw("ct-jpy-open");
    wait_until("the position", || {
        block(&node).positions.iter().any(|p| p.symbol == "USDJPY" && p.size == 100_000.0)
    });
    let jpy = block(&node).contract_value_of("USDJPY").order_notional(100_000.0, 150.0);
    assert!((jpy - 100_000.0).abs() < 1e-6, "{jpy}: dollars, not 15,000,000 yen");
    facts.reprice("USDJPY", 1.0 / 150.10, 10);
    let timer = facts
        .admission(vike_execution::testing::account_key("ctrader"), "USDJPY")
        .expect("the row");
    node.core.send_command(vike_execution::Command::AdmitSymbol(Box::new(timer)));
    node.send(sell_to_close("ct-jpy-close", "ctrader", "USDJPY", 100_000.0, 150.10), Some(&facts))
        .expect("closed");
    node.venue_saw("ct-jpy-close");
    let want = 10_000.0 / 150.10;
    wait_until("the realized PnL", || (block(&node).realized_pnl - want).abs() < 1e-6);
    assert!(
        block(&node).realized_pnl < 100.0,
        "nowhere near the 10,000 an unconverted engine books"
    );
    node.core.shutdown_and_join();
}

/// **The notional ceiling counts the cross in the ACCOUNT's currency**, for a symbol not admitted yet too: the
/// door sizes it with the facts' unit times the rate (`foreign_contract_value`), where it used to read the
/// unit alone. 100,000 euros at 0.85 is 114,750 dollars: refused by a ceiling of 100,000 (raw, 85,000 would
/// have passed), accepted by one of 120,000, and the refusal admits nothing.
#[test]
fn the_ceiling_counts_a_cross_in_the_accounts_currency() {
    let facts = Source::confirming(&[]).quoting("EURGBP", "GBP", 1.35);
    let mut node = Node::start_anchored(Venue::Oanda, "EURUSD", AccountTier::Demo, "USD");
    let order = limit("fx-cap", "oanda", "EURGBP", 100_000.0, 0.85);
    assert_eq!(
        foreign_contract_value(&order, &node.blocks(), Some(&facts)),
        Ok(Some(vike_model::ContractValue::linear(1.35))),
        "the unit times the rate"
    );
    node.limits = ControlLimits::new(ControlLimitsConfig {
        max_notional: Some(100_000.0),
        rate_per_sec: 1e9,
    });
    let over = node.send(order.clone(), Some(&facts)).expect_err("114,750 is over 100,000");
    assert!(over.contains("order notional 114750.00 exceeds"), "{over}");
    assert!(facts.commits().is_empty(), "a refused order admits nothing");
    node.limits = ControlLimits::new(ControlLimitsConfig {
        max_notional: Some(120_000.0),
        rate_per_sec: 1e9,
    });
    node.send(order, Some(&facts)).expect("114,750 is under 120,000");
    node.venue_saw("fx-cap");
    node.core.shutdown_and_join();
}

/// **The door refuses a cross it must not admit, in words**: a `live` account (the conversion is `demo`
/// only), a demo account with no account-wide ceiling, a venue with no rate source, and a rate that is not a
/// number each leave the symbol NOT admitted, where the same cross on an account that qualifies is a placement
/// carrying the currency and the rate. The interim fence is the daemon's: a source that answers a
/// plain pair carries no currency and is admitted as before.
#[test]
fn the_door_admits_a_cross_only_for_an_account_that_converts_and_has_a_rate() {
    let plan = |cmd: &CommandWire, block: vike_execution::VenueBlock, facts: &Source| {
        plan_submit_symbol(cmd, &[block], Some(facts), true)
    };
    let refused = |plan: SymbolPlan| match plan {
        SymbolPlan::Refuse(why) => why.text,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let cross = limit("c-1", "oanda", "EURGBP", 1000.0, 0.85);

    let facts = Source::confirming(&[]).quoting("EURGBP", "GBP", 1.35);
    match plan(&cross, engine_at("oanda", "EURUSD", AccountTier::Demo), &facts) {
        SymbolPlan::Place { admit: Some(a), .. } => {
            assert_eq!(
                (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                (Some("GBP"), Some(1.35))
            );
        }
        other => panic!("a demo account with a ceiling takes it: {other:?}"),
    }
    // cTrader has a rate source too (the mid of the conversion pair): a JPY-quoted pair on a demo account with a
    // ceiling is a placement carrying the currency and the rate (a yen is a FRACTION of a dollar), and the same
    // pair on a live ctrader account or one with no ceiling is refused like OANDA's.
    let yen = limit("c-4", "ctrader", "GBPJPY", 1000.0, 190.0);
    let yen_facts = Source::confirming(&[]).quoting("GBPJPY", "JPY", 1.0 / 150.0);
    match plan(&yen, engine_at("ctrader", "EURUSD", AccountTier::Demo), &yen_facts) {
        SymbolPlan::Place { admit: Some(a), .. } => {
            assert_eq!(
                (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                (Some("JPY"), Some(1.0 / 150.0))
            );
        }
        other => panic!("a ctrader demo account with a ceiling takes it: {other:?}"),
    }
    let live_yen =
        refused(plan(&yen, engine_at("ctrader", "EURUSD", AccountTier::Live), &yen_facts));
    assert!(live_yen.contains("`demo` account only") && live_yen.contains("GBPJPY"), "{live_yen}");
    let capless = Source::confirming(&[]).quoting("GBPJPY", "JPY", 1.0 / 150.0).uncapped();
    let why = refused(plan(&yen, engine_at("ctrader", "EURUSD", AccountTier::Demo), &capless));
    assert!(why.contains("exposure ceiling") && why.contains("quoted in JPY"), "{why}");

    let live = refused(plan(&cross, engine_at("oanda", "EURUSD", AccountTier::Live), &facts));
    assert!(live.contains("`demo` account only") && live.contains("`live`"), "{live}");
    assert!(live.contains("REFUSED") && live.contains("EURGBP"), "{live}");

    let uncapped = Source::confirming(&[]).quoting("EURGBP", "GBP", 1.35).uncapped();
    let why = refused(plan(&cross, engine_at("oanda", "EURUSD", AccountTier::Demo), &uncapped));
    assert!(why.contains("exposure ceiling") && why.contains("quoted in GBP"), "{why}");

    // A venue with no rate source: the daemon never quotes it, and a facts source that did is refused.
    let wandering = Source::confirming(&[]).quoting("ETHUSDT", "JPY", 1.0 / 150.0);
    let jpy = limit("c-2", "binance", "ETHUSDT", 1000.0, 190.0);
    let why = refused(plan(&jpy, engine_at("binance", "BTCUSDT", AccountTier::Demo), &wandering));
    assert!(
        why.contains("practice accounts of oanda, ctrader, ibkr, dukascopy, ig, fxcm only")
            && why.contains("binance has no rate source"),
        "{why}"
    );

    for bad in [0.0, -1.35, f64::NAN, f64::INFINITY] {
        let unpriced = Source::confirming(&[]).quoting("EURGBP", "GBP", bad);
        let why = refused(plan(&cross, engine_at("oanda", "EURUSD", AccountTier::Demo), &unpriced));
        assert!(
            why.contains("no rate, no admission") && why.contains("NOT admitted"),
            "{bad}: {why}"
        );
    }

    // A pair quoted in the account's own currency: no currency, no rate, admitted as before.
    let plain = limit("c-3", "oanda", "GBPUSD", 1000.0, 1.3);
    match plan(&plain, engine_at("oanda", "EURUSD", AccountTier::Demo), &Source::confirming(&[])) {
        SymbolPlan::Place { admit: Some(a), .. } => {
            assert_eq!((a.quote_currency, a.quote_rate, a.rate_as_of_ms), (None, None, None));
        }
        other => panic!("{other:?}"),
    }
}

/// **fxcm converts a quote currency on a capped `demo` account and nowhere else** (decision 0183, FXCM): the
/// venue is on the converting list, so the engine's ledger is anchored to the account's currency (the venue's
/// word or the ruling's assumed USD) under the same opt-in as OANDA, and since its price lane the door is
/// `Admits`: the rule itself, and each tier's answer for a foreign-quoted pair.
#[test]
fn fxcm_converts_only_on_a_capped_demo_account() {
    use crate::server::symbol_admission::currency::quote_conversion_refusal;
    assert_eq!(quote_conversion_refusal("fxcm", Some(AccountTier::Demo), true), None);
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why = quote_conversion_refusal("fxcm", Some(tier), true).expect("refused");
        assert!(why.contains("`demo` account only"), "{tier:?}: {why}");
    }
    let why = quote_conversion_refusal("fxcm", Some(AccountTier::Demo), false).expect("refused");
    assert!(why.contains("exposure ceiling"), "{why}");
}

/// **fxcm's door admits a pair its engine was not started on**, with the facts and the price the venue's price
/// lane answers: a pair in the account's own money on a `demo` account as it is; a foreign-quoted pair (USDJPY on
/// a USD account) with its currency and its rate, on a capped `demo` account only; never on a `paper` account, a
/// `live` one or a `demo` one with no account-wide ceiling. Each refusal names its cause and admits nothing, and
/// a user name in another case is the same pair (`usdjpy` is placed as `USDJPY`).
#[test]
fn fxcms_door_admits_a_pair_in_the_accounts_money_and_a_foreign_one_only_at_its_rate() {
    let plan = |cmd: &CommandWire, block: vike_execution::VenueBlock, facts: &Source| {
        plan_submit_symbol(cmd, &[block], Some(facts), true)
    };
    let refused = |plan: SymbolPlan| match plan {
        SymbolPlan::Refuse(why) => why.text,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let yen = limit("c-fx", "fxcm", "USDJPY", 1000.0, 150.10);
    let facts = Source::confirming(&[]).quoting("USDJPY", "JPY", 1.0 / 150.10);

    // demo + a ceiling: admitted, carrying the currency and the rate.
    match plan(&yen, engine_at("fxcm", "EURUSD", AccountTier::Demo), &facts) {
        SymbolPlan::Place { symbol, admit: Some(a), .. } => {
            assert_eq!(symbol, "USDJPY");
            assert_eq!(a.quote_currency.as_ref().map(vike_model::Asset::word), Some("JPY"));
            assert_eq!(a.quote_rate, Some(1.0 / 150.10));
        }
        other => panic!("a capped demo account takes it: {other:?}"),
    }
    // another case is the same pair
    let lower = limit("c-fx2", "fxcm", "usdjpy", 1000.0, 150.10);
    assert!(matches!(
        plan(&lower, engine_at("fxcm", "EURUSD", AccountTier::Demo), &facts),
        SymbolPlan::Place { symbol, admit: Some(_), .. } if symbol == "USDJPY"
    ));
    // the engine's own pair in another case is the engine's own symbol, with no lookup
    let own = limit("c-own", "fxcm", "eurusd", 1000.0, 1.1);
    assert!(matches!(
        plan(&own, engine_at("fxcm", "EURUSD", AccountTier::Demo), &facts),
        SymbolPlan::Place { symbol, admit: None, .. } if symbol == "EURUSD"
    ));

    // a live account and a demo one with no ceiling do not convert, so the pair-money fence is the answer
    let live = refused(plan(&yen, engine_at("fxcm", "EURUSD", AccountTier::Live), &facts));
    assert!(live.contains("quoted in JPY") && live.contains("nothing converts"), "{live}");
    let paper = refused(plan(&yen, engine_at("fxcm", "EURUSD", AccountTier::Paper), &facts));
    assert!(paper.contains("paper account trades only"), "{paper}");
    let uncapped = Source::confirming(&[]).quoting("USDJPY", "JPY", 1.0 / 150.10).uncapped();
    let why = refused(plan(&yen, engine_at("fxcm", "EURUSD", AccountTier::Demo), &uncapped));
    assert!(why.contains("quoted in JPY") && why.contains("nothing converts"), "{why}");
    // a gatewayhub that states no currency for a pair in another money: it would be booked at par
    let silent = Source::confirming(&[]);
    let why = refused(plan(&yen, engine_at("fxcm", "EURUSD", AccountTier::Demo), &silent));
    assert!(why.contains("quoted in JPY") && why.contains("no currency"), "{why}");
    assert!(why.contains("NOT admitted") && why.contains("never valued at par"), "{why}");
    let unrated = Source::confirming(&[]).quoting("USDJPY", "JPY", 0.0);
    let why = refused(plan(&yen, engine_at("fxcm", "EURUSD", AccountTier::Demo), &unrated));
    assert!(why.contains("no rate, no admission"), "{why}");

    // a pair in the account's own money: no currency, no rate, no ceiling needed
    let plain = limit("c-gbp", "fxcm", "GBPUSD", 1000.0, 1.35);
    match plan(
        &plain,
        engine_at("fxcm", "EURUSD", AccountTier::Demo),
        &Source::confirming(&[]).uncapped(),
    ) {
        SymbolPlan::Place { admit: Some(a), .. } => {
            assert_eq!((a.quote_currency, a.quote_rate, a.rate_as_of_ms), (None, None, None));
        }
        other => panic!("a pair in the account's own money is admitted as before: {other:?}"),
    }
    // a name that is not a pair is refused by the door itself, in words that name no other venue
    let junk = limit("c-bad", "fxcm", "EUR USD!", 1000.0, 1.1);
    let why = refused(plan(&junk, engine_at("fxcm", "EURUSD", AccountTier::Demo), &facts));
    assert!(why.contains("is not a symbol (letters and digits"), "the door's own grammar: {why}");
}

/// **Only an account that STATES a pound pair moves off its own mount** (`currency_mount`, the pair being the
/// account's `currency_symbol` fact: fxcm's pound account states `EURGBP`): its `EURUSD` is quoted in dollars, which its
/// ledger books at par, so a GBP account could not anchor its ledger on it (the node held the balance back and refused
/// every foreign-quoted pair: measured on the demo account, 2026-10-20). The pound pair `EURGBP` can. Every other case
/// keeps the symbol it has, which is today's behaviour: a USD account (the mount already carries it) and an UNSTATED
/// one (the node assumes USD), any other money (the stated pair does not count in it: held and refused, as before), an
/// account that states no pair, a mount that already carries the pound, and a venue whose mounts' names state no
/// money. (A mount somebody chose is never handed a pair at all: the start passes the fact only for a start on the
/// symbol the same row states, `VenueBackendGateway::start_adapter`.)
#[test]
fn only_an_account_that_states_a_pound_pair_moves_off_its_mount() {
    use crate::server::symbol_admission::currency::{currency_mount, unanchorable_mount};
    let mount =
        vike_secrets::fixture_account_symbol("fxcm").expect("an fxcm account states a symbol");
    assert_eq!(mount, "EURUSD", "PREMISE: the mount this rule exists for");
    let pair = Some("EURGBP");
    // The stated pair is honest: the mount does not anchor a pound ledger, the pair does.
    assert!(unanchorable_mount("fxcm", mount, "GBP").is_some(), "{mount} anchors GBP");
    assert_eq!(unanchorable_mount("fxcm", "EURGBP", "GBP"), None, "EURGBP must anchor GBP");
    assert_eq!(currency_mount("fxcm", mount, "GBP", pair), Some("EURGBP".to_string()));
    assert_eq!(
        currency_mount("fxcm", mount, "gbp", pair),
        Some("EURGBP".to_string()),
        "the code's case is no matter"
    );
    // The mount carries a dollar ledger already: nothing moves (a USD account is byte-identical).
    assert_eq!(currency_mount("fxcm", mount, "USD", pair), None);
    // Any other money keeps today's behaviour: the stated pair does not count in it, so the ledger stays unanchored.
    for currency in ["JPY", "EUR", "CHF", "AUD", "CAD", "NZD", "USDT", ""] {
        assert_eq!(
            currency_mount("fxcm", mount, currency, pair),
            None,
            "`{currency}` is not the pair's money"
        );
    }
    // An account that states no pair keeps its mount, whatever its money.
    assert_eq!(currency_mount("fxcm", mount, "GBP", None), None);
    // A pound pair needs no replacement.
    assert_eq!(currency_mount("fxcm", "EURGBP", "GBP", pair), None);
    // Every other venue, stating no pair, is untouched, whatever it is mounted on.
    for venue in ["oanda", "ctrader", "dukascopy", "ig", "ibkr", "binance", "bybit", "okx"] {
        let mount = vike_secrets::fixture_account_symbol(venue).unwrap_or("EURUSD");
        assert_eq!(currency_mount(venue, mount, "GBP", None), None, "{venue}");
    }
    // A venue whose mounts' names state no money is not judged, so even a stated pair moves nothing.
    for venue in ["binance", "bybit", "okx"] {
        let mount = vike_secrets::fixture_account_symbol(venue).expect("a stated symbol");
        assert_eq!(currency_mount(venue, mount, "GBP", pair), None, "{venue}");
    }
}

/// **A POUND fxcm account, mounted on `EURGBP`, takes the dollar pair `EURUSD` as a foreign-quoted symbol at the
/// GBPUSD rate** (the measured demo account, 2026-10-20: its currency is GBP, so the engine is mounted on a pound
/// pair, `AdapterBind::mount_symbol`): the facts state USD and the pounds-per-dollar rate (`1 / 1.35`), and the door
/// admits it on a capped `demo` account only; the engine's own pound pair passes untouched; never on a `live` or
/// `paper` account or one with no account-wide ceiling. ⚠ A PIN, not a red test: the door's rule is generic and was
/// right before the move existed, so this holds the claim the move relies on (what the node does with the engine it
/// is now handed); the tests that fail without the move are in `remote_backend_wire.rs` and the engine's own.
#[test]
fn a_pound_fxcm_engine_admits_the_dollar_pair_at_the_gbpusd_rate_on_a_capped_demo_account() {
    let plan = |cmd: &CommandWire, block: vike_execution::VenueBlock, facts: &Source| {
        plan_submit_symbol(cmd, &[block], Some(facts), true)
    };
    let refused = |plan: SymbolPlan| match plan {
        SymbolPlan::Refuse(why) => why.text,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let eurusd = limit("c-usd", "fxcm", "EURUSD", 1000.0, 1.1);
    let pounds_a_dollar = 1.0 / 1.35;
    let facts = Source::confirming(&[]).quoting("EURUSD", "USD", pounds_a_dollar);

    match plan(&eurusd, engine_at("fxcm", "EURGBP", AccountTier::Demo), &facts) {
        SymbolPlan::Place { symbol, admit: Some(a), .. } => {
            assert_eq!(symbol, "EURUSD");
            assert_eq!(a.quote_currency.as_ref().map(vike_model::Asset::word), Some("USD"));
            assert_eq!(a.quote_rate, Some(pounds_a_dollar));
        }
        other => panic!("a capped demo pound account takes the dollar pair: {other:?}"),
    }
    // the engine's own pair, in any case, is placed as it is with no lookup
    let own = limit("c-own", "fxcm", "eurgbp", 1000.0, 0.85);
    assert!(matches!(
        plan(&own, engine_at("fxcm", "EURGBP", AccountTier::Demo), &facts),
        SymbolPlan::Place { symbol, admit: None, .. } if symbol == "EURGBP"
    ));
    // a live account and a demo one with no ceiling do not convert: the dollar pair is a foreign money for them
    for (tier, source) in [
        (AccountTier::Live, Source::confirming(&[]).quoting("EURUSD", "USD", pounds_a_dollar)),
        (
            AccountTier::Demo,
            Source::confirming(&[]).quoting("EURUSD", "USD", pounds_a_dollar).uncapped(),
        ),
    ] {
        let why = refused(plan(&eurusd, engine_at("fxcm", "EURGBP", tier), &source));
        assert!(
            why.contains("quoted in USD") && why.contains("nothing converts"),
            "{tier:?}: {why}"
        );
    }
    let paper = refused(plan(&eurusd, engine_at("fxcm", "EURGBP", AccountTier::Paper), &facts));
    assert!(paper.contains("paper account trades only"), "{paper}");
    // a gatewayhub that states no currency for the dollar pair: it would be booked at par, so it is not admitted
    let silent = Source::confirming(&[]);
    let why = refused(plan(&eurusd, engine_at("fxcm", "EURGBP", AccountTier::Demo), &silent));
    assert!(why.contains("quoted in USD") && why.contains("no currency"), "{why}");
    assert!(why.contains("NOT admitted") && why.contains("never valued at par"), "{why}");
}

/// **An engine mounted on a pair whose money is NOT the account's currency is admitted no pair in the account's
/// currency** (the review's F1/F2): a labelled FXCM account on its own row's symbol, `USDJPY` (money JPY) on a USD
/// account, is not anchored to USD (`unanchorable_mount`: its mounted fills are booked at par in yen). A pair
/// quoted in the account's currency (`EURUSD`) carries no currency in the facts, so under the single-currency path
/// it would book dollars and yen at par in one ledger: the door refuses it, naming the money the engine counts
/// in. A pair in the MOUNT's own money (`EURJPY`) is the facts' to judge as for any engine: the door takes it
/// with its currency and rate, and the engine (not anchored, so `account-currency-unset`) is what refuses it next
/// (below, through a real core). Every other door test of this file mounts `EURUSD`, so this is the one that
/// holds the mismatched mount.
#[test]
fn fxcm_refuses_the_accounts_currency_pair_into_an_engine_mounted_on_another_money() {
    let plan = |cmd: &CommandWire, block: vike_execution::VenueBlock, facts: &Source| {
        plan_submit_symbol(cmd, &[block], Some(facts), true)
    };
    let refused = |plan: SymbolPlan| match plan {
        SymbolPlan::Refuse(why) => why.text,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let usd_pair = limit("c-eurusd", "fxcm", "EURUSD", 1000.0, 1.1);
    // the facts of a USD account for EURUSD: quoted in its own currency, so no currency, no rate
    let plain = Source::confirming(&[]);
    let why = refused(plan(&usd_pair, engine_at("fxcm", "USDJPY", AccountTier::Demo), &plain));
    assert!(why.contains("quoted in USD") && why.contains("no currency"), "{why}");
    assert!(why.contains("NOT admitted") && why.contains("never valued at par"), "{why}");
    // not converting (no ceiling): the old words, naming the engine's money
    let uncapped = Source::confirming(&[]).uncapped();
    let why = refused(plan(&usd_pair, engine_at("fxcm", "USDJPY", AccountTier::Demo), &uncapped));
    assert!(why.contains("counts its money in JPY") && why.contains("nothing converts"), "{why}");
    // the mount's own money: the facts are asked, and they state JPY against an account currency that is another
    // one (USD). An anchored engine has mount money == account money, so a stated currency here means THIS engine
    // is not anchored: it would refuse the admission (`account-currency-unset`) after the door had made the price
    // lane's place permanent (`TradeLeaseRegistry::admitted`). The door refuses it first (the review's F-1).
    let yen_cross = limit("c-eurjpy", "fxcm", "EURJPY", 1000.0, 165.0);
    let quoting = Source::confirming(&[]).quoting("EURJPY", "JPY", 1.0 / 150.0);
    let why = refused(plan(&yen_cross, engine_at("fxcm", "USDJPY", AccountTier::Demo), &quoting));
    assert!(why.contains("not anchored") && why.contains("account-currency-unset"), "{why}");
    assert!(why.contains("quoted in JPY") && why.contains("`USDJPY`"), "{why}");
    // ...and the same pair into an engine mounted on a pair in the ACCOUNT's money (EURUSD) is the ordinary
    // foreign-quoted admission: money USD != JPY, so the facts' currency and rate are demanded and given
    match plan(&yen_cross, engine_at("fxcm", "EURUSD", AccountTier::Demo), &quoting) {
        SymbolPlan::Place { admit: Some(a), .. } => {
            assert_eq!(
                (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                (Some("JPY"), Some(1.0 / 150.0))
            );
        }
        other => panic!("an anchored engine takes a foreign-quoted pair at its rate: {other:?}"),
    }
}

/// The other half of the one above, through a REAL core: the engine mounted on `USDJPY` that has not been told the
/// account's currency (an unanchored ledger) takes neither pair. The dollar pair is refused at the door; the yen
/// cross passes the door and is refused by the engine (`account-currency-unset`), so it is never traded and never
/// reaches the venue. A later order on the mounted pair is the proof that both earlier commands were folded.
#[test]
fn an_unanchored_usdjpy_engine_trades_neither_the_dollar_pair_nor_the_yen_cross() {
    let facts = Source::confirming(&[]).quoting("EURJPY", "JPY", 1.0 / 150.0);
    let mut node = Node::start("fxcm", "USDJPY", AccountTier::Demo);
    let why = node
        .send(limit("dollar", "fxcm", "EURUSD", 1000.0, 1.1), Some(&facts))
        .expect_err("a dollar pair into a yen engine");
    assert!(why.contains("no currency") || why.contains("nothing converts"), "{why}");
    // the yen cross is refused at the DOOR now (the engine is not anchored, so it would have refused the admission
    // after `TradeLeaseRegistry::admitted` had made the price lane's place permanent): no command was enqueued and the
    // facts source was never told to commit the symbol (its lane place stays the door's to reap)
    let why = node
        .send(limit("yen", "fxcm", "EURJPY", 1000.0, 165.0), Some(&facts))
        .expect_err("a yen cross into an unanchored yen engine");
    assert!(why.contains("not anchored") && why.contains("account-currency-unset"), "{why}");
    assert!(facts.commits().is_empty(), "no symbol was committed: {:?}", facts.commits());
    node.send(limit("own", "fxcm", "USDJPY", 1000.0, 150.0), None).expect("the mounted pair");
    node.venue_saw("own");
    assert!(
        !node.blocks().iter().any(|b| b.trades("EURUSD") || b.trades("EURJPY")),
        "neither pair is traded: {:?}",
        node.blocks()
    );
    let seen: Vec<String> =
        node.submitted.lock().unwrap().iter().map(|o| o.symbol.to_string()).collect();
    assert_eq!(seen, ["USDJPY"], "only the mounted pair reached the venue");
    node.core.shutdown_and_join();
}

/// **A USDJPY unit closed 0.10 above its entry realizes 66.62 dollars on FXCM too**, through the real core: the
/// door admits the pair at the rate FXCM's conversion pair states (`1/150`, then `1/150.10`), the position opens at
/// 100,000 dollars of notional and the close books `10,000 / 150.10`, never the 10,000 "dollars" an unconverted
/// engine would. (The rate is scripted here; its derivation from a docs-shaped Offers table is
/// `crates/bridges/fxcm/tests/fxcm_price_lane_money.rs`'s.)
#[test]
fn a_usdjpy_unit_closed_ten_pips_up_realizes_66_dollars_on_fxcm_too() {
    let realized = usdjpy_unit_closed_ten_pips_up_on("fxcm");
    assert!((realized - 66.62).abs() < 1e-2, "{realized}");
}

// ---- a EUR account on a USD-quoted mount: every pair converts into EUR (decision 0183, the mounted-symbol amendment) ----

/// A published block of an account whose ledger was told `ledger` (a non-dollar currency), mounted on `symbol`.
fn ledger_engine_at(
    venue: &str,
    symbol: &str,
    tier: AccountTier,
    ledger: &str,
) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock { ledger_currency: ledger.into(), ..engine_at(venue, symbol, tier) }
}

/// The pairs a EUR account trades beside its mounted `EURUSD`, with the currency each is quoted in and the rate
/// the lane states for it: EUR per ONE unit of that currency, at EURUSD 1.16, GBPUSD 1.35, USDJPY 150, EURJPY
/// 168.49, EURGBP 0.8593, EURCHF 0.94, EURAUD 1.64, EURCAD 1.62.
fn eur_pairs() -> [(&'static str, &'static str, f64); 7] {
    [
        ("GBPUSD", "USD", 1.0 / 1.16),
        ("USDJPY", "JPY", 1.0 / 174.0),
        ("EURJPY", "JPY", 1.0 / 168.49),
        ("EURGBP", "GBP", 1.0 / 0.8593),
        ("EURCHF", "CHF", 1.0 / 0.94),
        ("EURAUD", "AUD", 1.0 / 1.64),
        ("EURCAD", "CAD", 1.0 / 1.62),
    ]
}

/// **A EUR demo account with the ceiling armed is admitted the dollar pairs and every cross at the rate the lane
/// states** (fxcm, oanda, ctrader): the engine's ledger is EUR (`VenueBlock::ledger_currency`) over its USD-quoted
/// mount, which the amendment declares foreign-quoted, so a pair quoted in USD is a foreign symbol like USDJPY and
/// the door asks the facts' currency and rate for it, where it refused it as "a pair in the mount's own money for
/// which the facts state a currency: the engine's ledger is not anchored". RED on origin/main for fxcm (the
/// pair-money fence read the MOUNT's money, USD, as the ledger's).
#[test]
fn a_eur_account_is_admitted_every_pair_at_its_rate_with_the_ceiling() {
    for venue in ["fxcm", "oanda", "ctrader"] {
        for (pair, currency, rate) in eur_pairs() {
            let facts = Source::confirming(&[]).quoting(pair, currency, rate);
            let order = limit("e-pair", venue, pair, 1000.0, 1.2);
            let block = ledger_engine_at(venue, "EURUSD", AccountTier::Demo, "EUR");
            match plan_submit_symbol(&order, &[block], Some(&facts), true) {
                SymbolPlan::Place { symbol, admit: Some(a), .. } => {
                    assert_eq!(symbol, pair, "{venue}");
                    assert_eq!(
                        (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                        (Some(currency), Some(rate)),
                        "{venue}/{pair}"
                    );
                }
                other => panic!("{venue}/{pair}: a EUR account with a ceiling takes it: {other:?}"),
            }
        }
    }
}

/// **The same pairs are refused without the ceiling and on a `live` or `paper` account, in the engine's words**: a
/// conversion is demo-only and needs an account-wide ceiling, which the amendment does not open (`live` stays
/// closed: decision 0183's "the live tier for any converting venue" is not built).
#[test]
fn a_eur_account_is_refused_every_pair_without_the_ceiling_and_on_live_and_paper() {
    let refused = |plan: SymbolPlan| match plan {
        SymbolPlan::Refuse(why) => why.text,
        other => panic!("expected a refusal, got {other:?}"),
    };
    for venue in ["fxcm", "oanda", "ctrader"] {
        for (pair, currency, rate) in eur_pairs() {
            let order = limit("e-no", venue, pair, 1000.0, 1.2);
            let plan = |tier: AccountTier, facts: &Source| {
                let block = ledger_engine_at(venue, "EURUSD", tier, "EUR");
                plan_submit_symbol(&order, &[block], Some(facts), true)
            };
            let capped = Source::confirming(&[]).quoting(pair, currency, rate);
            let uncapped = Source::confirming(&[]).quoting(pair, currency, rate).uncapped();

            let why = refused(plan(AccountTier::Demo, &uncapped));
            assert!(
                why.contains("exposure ceiling") || why.contains("nothing converts"),
                "{venue}/{pair}: no ceiling: {why}"
            );
            assert!(why.contains(pair) && why.contains("REFUSED"), "{venue}/{pair}: {why}");
            let live = refused(plan(AccountTier::Live, &capped));
            assert!(
                live.contains("`demo` account only") || live.contains("nothing converts"),
                "{venue}/{pair}: live: {live}"
            );
            let paper = refused(plan(AccountTier::Paper, &capped));
            assert!(paper.contains("paper account trades only"), "{venue}/{pair}: paper: {paper}");
        }
    }
}

/// **An engine whose ledger was never told a non-dollar currency keeps the mount's money as the ledger's** (the
/// rule this amendment widened): `ledger_currency` empty is the dollar group and every untold engine, and the door reads
/// the mount's money for it as it always did, so the dollar pair into a yen-mounted engine is refused exactly as
/// before (`fxcm_refuses_the_accounts_currency_pair_into_an_engine_mounted_on_another_money` holds the words).
#[test]
fn an_engine_with_no_told_ledger_keeps_the_mounts_money_as_the_ledgers() {
    let facts = Source::confirming(&[]).quoting("GBPUSD", "USD", 1.0 / 1.16);
    let order = limit("e-old", "fxcm", "GBPUSD", 1000.0, 1.2);
    // the mount is quoted in USD and the facts state USD: for an engine in the dollar group that is the F-1 case
    // (a stated currency against an account whose ledger is another one), refused as before
    let block = engine_at("fxcm", "EURUSD", AccountTier::Demo);
    match plan_submit_symbol(&order, &[block], Some(&facts), true) {
        SymbolPlan::Refuse(why) => assert!(why.text.contains("not anchored"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// **A EUR account on its mounted `EURUSD` trades GBPUSD through a REAL core and books it in EUR**: the engine is
/// told EUR with its mount declared in USD (the assembly's two calls), the door admits GBPUSD at EUR per USD, and
/// the published block carries the effective contract value (1,250 x 1.25 x 0.862 EUR of notional for 1,000 units
/// at 1.25) and the rate table in EUR.
#[test]
fn a_eur_account_books_a_dollar_pair_in_eur_through_a_real_core() {
    let rate = 1.0 / 1.16;
    let facts = Source::confirming(&[]).quoting("GBPUSD", "USD", rate);
    let mut node =
        Node::start_foreign_mount(Venue::Fxcm, "EURUSD", AccountTier::Demo, "EUR", "USD");
    node.send(limit("eur-1", "fxcm", "GBPUSD", 1000.0, 1.25), Some(&facts)).expect("accepted");
    node.venue_saw("eur-1");
    wait_until("the admission to publish", || node.blocks().iter().any(|b| b.trades("GBPUSD")));
    let published = block(&node);
    assert_eq!(&*published.ledger_currency, "EUR", "the ledger is the account's money");
    let notional = published.contract_value_of("GBPUSD").order_notional(1000.0, 1.25);
    assert!((notional - 1000.0 * 1.25 * rate).abs() < 1e-9, "{notional}: EUR, not 1,250 dollars");
    let [row] = &published.quote_rates[..] else { panic!("one rate: {:?}", published.quote_rates) };
    assert_eq!((&*row.currency, row.rate, row.stale), ("USD", rate, false));
    // the mounted pair shares that rate: it is rated by its sibling quoted in USD, not booked at par
    let mount = published.contract_value_of("EURUSD");
    assert_eq!(mount.per_unit.to_bits(), rate.to_bits(), "the declared mount is rated at once");
    node.core.shutdown_and_join();
}
