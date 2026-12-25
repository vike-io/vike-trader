//! **The per-symbol money facts over the REAL lease** (`TradeLeaseRegistry` over a `TradeLease`, against a scripted
//! gatewayhub that speaks the real protocol): what the node keeps of the daemon's answers and when it keeps it.
//!
//! * **The symbol's own leverage** (decision 0182's per-symbol twin). Only a COMMIT (`TradeUp::SymbolProperties`
//!   with `probe: false`, which `TradeLeaseRegistry::admitted` and `tell_daemon` send) can bring a figure, because
//!   only a commit may ask the exchange anything. The figure is kept per `(route key, symbol)` (set on a
//!   figure, removed when a commit confirmed none, left alone by a commit that failed), the facts answer
//!   states it as `initial_margin_requirement = 1 / figure` so a refresh restates it, and a stopped engine forgets it.
//!
//! * **A symbol quoted in another currency than the account's** (decision 0183, phase 1). A node that says it
//!   converts (`TradeLease::convert_quotes`) is answered the quote currency and the rate; one that never did
//!   is refused by the daemon's fence. The node takes the answer only with a usable, fresh rate and only for an
//!   account the rule lets convert (`vike_tradehub_core::quote_conversion_tier_refusal`), reuses it for
//!   [`RATE_FRESH_FOR`] and no longer, and the timer re-reads a held position's rate and hands the fresh
//!   admission to the core's lane.
//!
//! The venue is named `binance` because it is the daemon the fake peer plays; the facts are asked as `oanda`,
//! the one venue the conversion exists for, because the rule names it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vike_execution::Command;
use vike_gatewayhub_client::proto::{
    PROPERTIES_BUSY, SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, SymbolPropertiesWire,
    TradeDown, TradeUp,
};
use vike_tradehub::server::symbol_admission::SymbolAdmitter;
use vike_tradehub::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;

use vike_gatewayhub_client::test_support::fake_trade_peer;

use fake_trade_peer::{Step, TradePeer, TradePeerConfig, default_script, open};
use vike_log::poll::wait_until;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountRef;

const ROUTE: AccountRef = AccountRef::sole_account_of(Venue::Binance);
const SOL: &str = "SOLUSDT.P";

/// A symbol the scripted daemon quotes in another currency than the account's.
#[derive(Clone)]
struct Foreign {
    currency: &'static str,
    /// What the daemon states one unit of `currency` is worth in the account's currency (`None`: it states none).
    rate: Option<f64>,
    /// How old the rate is when the daemon answers, ms (negative: from the node's future).
    age_ms: i64,
}

/// What the scripted daemon does with a facts request.
#[derive(Default)]
struct Daemon {
    /// The leverage a COMMIT of each symbol confirms (absent: nothing).
    confirms: Mutex<HashMap<String, f64>>,
    /// Every facts request, in order: `(symbol, probe)`.
    asked: Mutex<Vec<(String, bool)>>,
    /// Whether each facts request said the node converts a quote currency (`TradeUp::SymbolProperties::quoted`).
    quoted_asks: Mutex<Vec<bool>>,
    /// The symbols quoted in another currency than the account's. Answered with their rate only to a node
    /// that asked `quoted`; to any other, with the fence's refusal.
    foreign: Mutex<HashMap<String, Foreign>>,
    /// Answer every commit "busy" (a transient failure, `Unavailable` at the node).
    busy: AtomicBool,
    /// The ledger currency the daemon says a quoted rate is expressed in (`SymbolPropertiesWire::account_currency`), as
    /// ibkr's does; absent: it states none, as oanda's does.
    ledger: Mutex<Option<&'static str>>,
    /// How long the daemon takes over each facts answer, ms (a slow venue).
    delay_ms: AtomicU64,
    /// The margin rate the daemon states for a symbol on every answer (`SymbolPropertiesWire::margin_rate`, IG's
    /// `marginFactor`); absent: it states none.
    margins: Mutex<HashMap<String, f64>>,
    /// The market NAMES the daemon resolves to a symbol (polymarket's `slug:Outcome` to the outcome's token id): the
    /// facts it answers a name with say which symbol they are for (`SymbolPropertiesWire::symbol`).
    named: Mutex<HashMap<String, String>>,
    /// The margin mode the daemon states for a symbol on every answer (`SymbolPropertiesWire::margin_mode`, an
    /// isolated-only coin or a spot pair); absent: it states none.
    modes: Mutex<HashMap<String, vike_model::MarginMode>>,
    /// Whether each facts request said this node books a margin mode (`TradeUp::SymbolProperties::modes`).
    mode_asks: Mutex<Vec<bool>>,
}

impl Daemon {
    fn state_margin(&self, symbol: &str, rate: f64) {
        self.margins.lock().unwrap().insert(symbol.to_string(), rate);
    }

    fn asked(&self) -> Vec<(String, bool)> {
        self.asked.lock().unwrap().clone()
    }

    fn quote(&self, symbol: &str, currency_value: &'static str, rate: Option<f64>, age_ms: i64) {
        self.foreign
            .lock()
            .unwrap()
            .insert(symbol.to_string(), Foreign { currency: currency_value, rate, age_ms });
    }

    fn confirm(&self, symbol: &str, figure: f64) {
        self.confirms.lock().unwrap().insert(symbol.to_string(), figure);
    }

    fn confirm_nothing(&self, symbol: &str) {
        self.confirms.lock().unwrap().remove(symbol);
    }
}

fn facts_of(leverage: Option<f64>) -> SymbolPropertiesWire {
    vike_gatewayhub_client::test_support::fake_trade_peer::symbol_facts(0.001, leverage)
}

/// A fake gatewayhub whose symbol facts are the daemon's: a look carries no figure, a commit the one the
/// daemon confirms for the symbol.
fn gateway(daemon: &Arc<Daemon>) -> TradePeer {
    let base = default_script();
    let daemon = Arc::clone(daemon);
    TradePeer::start(TradePeerConfig::new().with_script(move |frame| match frame {
        TradeUp::SymbolProperties { rid, symbol, probe, quoted, modes, .. } => {
            daemon.asked.lock().unwrap().push((symbol.clone(), *probe));
            daemon.quoted_asks.lock().unwrap().push(*quoted);
            daemon.mode_asks.lock().unwrap().push(*modes);
            let foreign = daemon.foreign.lock().unwrap().get(symbol).cloned();
            let facts = if !*probe && daemon.busy.load(Ordering::SeqCst) {
                Err(SymbolPropertiesRefusal {
                    code: SymbolPropertiesRefusalCode::Busy,
                    reason: PROPERTIES_BUSY.to_string(),
                    refusal_id: None,
                })
            } else if let Some(foreign) = foreign {
                if *quoted {
                    Ok(SymbolPropertiesWire {
                        quote_currency: vike_model::Asset::from_word(foreign.currency),
                        quote_rate: foreign.rate,
                        rate_as_of_ms: Some(vike_model::now_ms() - foreign.age_ms),
                        account_currency: daemon
                            .ledger
                            .lock()
                            .unwrap()
                            .and_then(vike_model::Asset::from_word),
                        ..facts_of(None)
                    })
                } else {
                    Err(SymbolPropertiesRefusal {
                        code: SymbolPropertiesRefusalCode::Verdict,
                        reason: format!(
                            "oanda: {symbol} is quoted in {} but this account's currency is USD",
                            foreign.currency
                        ),
                        refusal_id: None,
                    })
                }
            } else {
                let leverage = if *probe {
                    None
                } else {
                    daemon.confirms.lock().unwrap().get(symbol).copied()
                };
                // a daemon that STATES its ledger (`ledger`) states it on a converting node's plain answer too
                let account_ccy = if *quoted {
                    daemon.ledger.lock().unwrap().and_then(vike_model::Asset::from_word)
                } else {
                    None
                };
                let margin_rate = daemon.margins.lock().unwrap().get(symbol).copied();
                let resolved = daemon.named.lock().unwrap().get(symbol).cloned();
                let margin_mode = daemon.modes.lock().unwrap().get(symbol).copied();
                Ok(SymbolPropertiesWire {
                    account_currency: account_ccy,
                    margin_rate,
                    symbol: resolved,
                    margin_mode,
                    ..facts_of(leverage)
                })
            };
            // Held `delay_ms`, saying a heartbeat every 250 ms meanwhile: a silent hold past the lease's read deadline
            // (three of this peer's 500 ms heartbeats) is a dead link, so a slow answer of seconds needs them.
            let mut slow = Duration::from_millis(daemon.delay_ms.load(Ordering::SeqCst));
            let mut steps = Vec::new();
            while !slow.is_zero() {
                let nap = slow.min(Duration::from_millis(250));
                steps.extend([Step::Sleep(nap), Step::Send(TradeDown::Heartbeat)]);
                slow -= nap;
            }
            steps.push(Step::Send(TradeDown::SymbolPropertiesReply {
                rid: *rid,
                properties: facts,
            }));
            steps
        }
        other => base(other),
    }))
}

/// A registry with the fake daemon's lease registered under [`ROUTE`]. The lane and the peer stay alive
/// with it.
fn lease(daemon: &Arc<Daemon>) -> (TradeLeaseRegistry, TradePeer, fake_trade_peer::Lane) {
    let (facts, peer, lane, _session) = lease_keeping(daemon);
    (facts, peer, lane)
}

/// [`lease`], also handing back the session the registry holds (to see what the daemon was told, and to
/// restart the daemon under it).
fn lease_keeping(
    daemon: &Arc<Daemon>,
) -> (TradeLeaseRegistry, TradePeer, fake_trade_peer::Lane, vike_gatewayhub_client::trade::TradeLease)
{
    let peer = gateway(daemon);
    let (session, lane) = open(&peer, "symbol-money-wire");
    let facts = TradeLeaseRegistry::default();
    facts.register(ROUTE, session.clone());
    (facts, peer, lane, session)
}

/// Restart the daemon behind `session` and wait until the lease knows the NEW one was told nothing of `symbol`.
fn replace_the_daemon(
    peer: &TradePeer,
    session: &vike_gatewayhub_client::trade::TradeLease,
    symbol: &str,
) {
    peer.restart();
    assert!(
        wait_until(Duration::from_secs(5), || !session.has_told(symbol)),
        "the new daemon has been told nothing"
    );
}

/// **A look never carries a figure and a commit keeps the one the daemon confirmed**: the Preview's lookup
/// asks the daemon with `probe: true` (which the daemon answers without touching the exchange), so the facts
/// answer states no margin rate; the commit (`admitted`) brings the figure, and from then on every answer
/// states `1 / 10`, a cached one included.
#[test]
fn a_look_confirms_nothing_and_a_commit_keeps_the_figure() {
    let daemon = Arc::new(Daemon::default());
    daemon.confirm(SOL, 10.0);
    let (facts, _peer, _lane) = lease(&daemon);

    let looked = facts.admission(ROUTE, SOL).expect("the look is answered");
    assert_eq!(looked.initial_margin_requirement, None, "a look asks the exchange nothing");
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), None);
    assert_eq!(daemon.asked(), [(SOL.to_string(), true)], "one probe, no commit yet");

    facts.admitted(ROUTE, SOL);
    assert_eq!(daemon.asked(), [(SOL.to_string(), true), (SOL.to_string(), false)]);
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), Some(10.0));

    let again = facts.admission(ROUTE, SOL).expect("answered from the kept facts");
    assert_eq!(
        again.initial_margin_requirement,
        Some(1.0 / 10.0),
        "the answer restates the symbol's rate"
    );
    assert_eq!(daemon.asked().len(), 2, "the kept answer cost no round trip");
}

/// **A margin rate the VENUE states for a symbol (IG's `marginFactor`) is the symbol's own `initial_margin_requirement`**, on a
/// look, on a cached answer and on a refresh, with no commit to the exchange; and a leverage a commit CONFIRMED
/// (the account's own choice) wins over it. A symbol whose answer states none is left at the engine's rate.
///
/// MUTATION PROOF: set `initial_margin_requirement: None` where `lookup` builds the admission - the first assertion fails.
#[test]
fn a_margin_rate_the_venue_states_is_the_symbols_own_and_a_confirmed_leverage_wins() {
    let daemon = Arc::new(Daemon::default());
    daemon.state_margin(SOL, 0.0333);
    let (facts, _peer, _lane) = lease(&daemon);

    let looked = facts.admission(ROUTE, SOL).expect("the look is answered");
    assert_eq!(
        looked.initial_margin_requirement,
        Some(0.0333),
        "the venue's own rate rides the look"
    );
    assert_eq!(
        facts.confirmed_leverage(ROUTE, SOL),
        None,
        "and it is no leverage anybody was seen holding"
    );
    let again = facts.admission(ROUTE, SOL).expect("answered from the kept facts");
    assert_eq!(again.initial_margin_requirement, Some(0.0333), "a cached answer restates it");
    assert_eq!(daemon.asked().len(), 1, "the kept answer cost no round trip");

    let silent = facts.admission(ROUTE, "ETHUSDT.P").expect("answered");
    assert_eq!(
        silent.initial_margin_requirement, None,
        "a symbol the venue states no rate for keeps the engine's"
    );

    daemon.confirm(SOL, 10.0);
    facts.admitted(ROUTE, SOL);
    let confirmed = facts.admission(ROUTE, SOL).expect("answered");
    assert_eq!(
        confirmed.initial_margin_requirement,
        Some(1.0 / 10.0),
        "the account's confirmed leverage wins"
    );
}

/// **A market NAME the daemon resolves is answered, and kept, under the symbol it resolved to** (polymarket: the
/// operator types `slug:Outcome`, the daemon reads Gamma and answers the facts of the outcome's TOKEN, saying
/// which). `resolve` is that answer's symbol; the facts are filed under it, so the planner's next ask (the
/// admission of the token) costs no second round trip; a symbol already in the venue's spelling answers itself.
///
/// MUTATION PROOF: build the admission from the ASKED symbol in `TradeLeaseRegistry::lookup` and the token ask below
/// costs a second round trip (and `resolve` answers the name back).
#[test]
fn a_name_the_daemon_resolves_is_kept_under_the_symbol_it_resolved_to() {
    const NAME: &str = "rain-market:Yes";
    const TOKEN: &str =
        "71321045679252212594626385532706912750332728571942532289631379312455583992563";
    let daemon = Arc::new(Daemon::default());
    daemon.named.lock().unwrap().insert(NAME.to_string(), TOKEN.to_string());
    let (facts, _peer, _lane) = lease(&daemon);

    assert_eq!(facts.resolve(ROUTE, NAME).as_deref(), Ok(TOKEN), "the daemon's word");
    assert_eq!(daemon.asked(), [(NAME.to_string(), true)], "one look, asked by the typed text");
    let admission = facts.admission(ROUTE, TOKEN).expect("kept under the token");
    assert_eq!((admission.symbol.as_str(), admission.grid.tick_size), (TOKEN, Some(0.01)));
    assert_eq!(daemon.asked().len(), 1, "the token's facts cost no second round trip");
    assert_eq!(facts.resolve(ROUTE, SOL).as_deref(), Ok(SOL), "a symbol answers itself");
}

/// **The margin mode the venue holds a symbol in is the admission's own `margin_mode`** (decision 0218), on a
/// look, a cached answer and a commit's restatement, and every request says this node books one
/// (`modes: true`) so the daemon answers it; a symbol the daemon states no mode for stays at the type default.
///
/// MUTATION PROOF: set `margin_mode: None` where `lookup` builds the admission - the first assertion fails.
#[test]
fn a_margin_mode_the_venue_states_is_the_admissions_own() {
    use vike_model::MarginMode::{Cash, Isolated};
    let daemon = Arc::new(Daemon::default());
    daemon.modes.lock().unwrap().insert(SOL.to_string(), Isolated);
    daemon.modes.lock().unwrap().insert("HYPE/USDC".to_string(), Cash);
    daemon.state_margin("HYPE/USDC", 1.0);
    let (facts, _peer, _lane) = lease(&daemon);

    let looked = facts.admission(ROUTE, SOL).expect("the look is answered");
    assert_eq!(looked.margin_mode, Some(Isolated), "the venue's own mode rides the look");
    assert_eq!(looked.initial_margin_requirement, None, "and states no margin rate of its own");
    let again = facts.admission(ROUTE, SOL).expect("answered from the kept facts");
    assert_eq!(again.margin_mode, Some(Isolated), "a cached answer restates it");
    let spot = facts.admission(ROUTE, "HYPE/USDC").expect("answered");
    assert_eq!((spot.margin_mode, spot.initial_margin_requirement), (Some(Cash), Some(1.0)));
    let plain = facts.admission(ROUTE, "ETHUSDT.P").expect("answered");
    assert_eq!(plain.margin_mode, None, "a symbol the venue states no mode for stays cross");

    facts.admitted(ROUTE, SOL);
    let committed = facts.admission(ROUTE, SOL).expect("answered");
    assert_eq!(committed.margin_mode, Some(Isolated), "a commit leaves it");
    assert!(
        daemon.mode_asks.lock().unwrap().iter().all(|asked| *asked),
        "every request said this node books a margin mode"
    );
}

/// **A commit that confirmed nothing forgets the figure**, so a refresh stops stating a rate the venue is no
/// longer seen holding (the engine's row can only be replaced, never cleared: a repeat `None` leaves the old
/// per-symbol row, which `vike-execution`'s `quote_margin` tests pin). Such a commit only runs for a symbol the
/// daemon has NOT been told (a settled one is not committed again), which is a NEW daemon: a gatewayhub restart.
#[test]
fn a_commit_that_confirms_nothing_removes_the_figure() {
    let daemon = Arc::new(Daemon::default());
    daemon.confirm(SOL, 10.0);
    let (facts, peer, _lane, session) = lease_keeping(&daemon);
    facts.admitted(ROUTE, SOL);
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), Some(10.0));

    replace_the_daemon(&peer, &session, SOL);
    daemon.confirm_nothing(SOL);
    assert!(facts.tell_daemon(ROUTE, SOL).is_ok(), "the commit itself took");
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), None);
    let after = facts.admission(ROUTE, SOL).expect("answered");
    assert_eq!(after.initial_margin_requirement, None);
}

/// **A symbol the daemon holds a confirmed leverage for is not committed again** (the review's F2): the commit
/// takes seconds and could move the leverage under an open position, and the figure is fixed for the engine's
/// life, so a second admission (the facts refresh every ten minutes of an actively traded symbol) and the
/// retry's `tell_daemon` ask the daemon NOTHING. A symbol that confirmed nothing is committed again (it may
/// confirm now), except by `tell_daemon`, whose question (was the daemon told?) is already answered.
#[test]
fn a_settled_symbol_is_not_committed_again_and_an_unconfirmed_one_is() {
    let daemon = Arc::new(Daemon::default());
    daemon.confirm(SOL, 10.0);
    let (facts, _peer, _lane) = lease(&daemon);
    facts.admitted(ROUTE, SOL);
    assert_eq!(daemon.asked(), [(SOL.to_string(), false)]);
    facts.admitted(ROUTE, SOL);
    assert!(facts.tell_daemon(ROUTE, SOL).is_ok());
    assert_eq!(daemon.asked().len(), 1, "settled: no second commit, no third");
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), Some(10.0));

    let eth = "ETHUSDT.P";
    facts.admitted(ROUTE, eth);
    facts.admitted(ROUTE, eth);
    let commits = daemon.asked().iter().filter(|(s, probe)| s == eth && !probe).count();
    assert_eq!(commits, 2, "nothing confirmed: the next admission asks again");
    assert!(facts.tell_daemon(ROUTE, eth).is_ok(), "the daemon was told");
    let commits = daemon.asked().iter().filter(|(s, probe)| s == eth && !probe).count();
    assert_eq!(commits, 2, "and tell_daemon does not repeat a commit that took");
}

/// **A commit that times out, or fails, is "unconfirmed"** (the review's F4): the symbol stays at the engine's
/// own rate (no figure kept, so no second `AdmitSymbol`), the failure is `tell_daemon`'s `Err` for the boot's
/// retry, and the next commit that runs confirms it.
#[test]
fn a_first_commit_that_fails_leaves_the_symbol_unconfirmed_until_the_next_one() {
    let daemon = Arc::new(Daemon::default());
    daemon.confirm(SOL, 10.0);
    let (facts, _peer, _lane) = lease(&daemon);
    daemon.busy.store(true, Ordering::SeqCst);
    facts.admitted(ROUTE, SOL);
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), None);
    assert!(facts.tell_daemon(ROUTE, SOL).is_err());
    assert_eq!(facts.admission(ROUTE, SOL).expect("answered").initial_margin_requirement, None);

    daemon.busy.store(false, Ordering::SeqCst);
    assert!(facts.tell_daemon(ROUTE, SOL).is_ok());
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), Some(10.0), "the next commit confirms it");
}

/// **A commit that FAILED says nothing**: the figure the last commit left stands (a busy daemon is not a
/// verdict about the venue), and the failure is `tell_daemon`'s `Err`, which the boot's retry counts. (The
/// commit that fails is one to a NEW daemon: a settled symbol is not committed again.)
#[test]
fn a_failed_commit_leaves_the_figure_as_it_was() {
    let daemon = Arc::new(Daemon::default());
    daemon.confirm(SOL, 10.0);
    let (facts, peer, _lane, session) = lease_keeping(&daemon);
    facts.admitted(ROUTE, SOL);

    replace_the_daemon(&peer, &session, SOL);
    daemon.busy.store(true, Ordering::SeqCst);
    daemon.confirm_nothing(SOL);
    assert!(facts.tell_daemon(ROUTE, SOL).is_err(), "the daemon was busy");
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), Some(10.0), "nothing was learned");
}

/// **A figure that is no leverage is no figure** (a daemon bug must not make the engine refuse the whole
/// admission with `bad-im-requirement`): below 1x, zero, negative and not-a-number are dropped at the door
/// of the map, and the facts answer states no rate.
#[test]
fn a_figure_that_is_no_leverage_is_not_kept() {
    for bad in [0.5, 0.0, -2.0, f64::NAN, f64::INFINITY] {
        let daemon = Arc::new(Daemon::default());
        daemon.confirm(SOL, bad);
        let (facts, _peer, _lane) = lease(&daemon);
        facts.admitted(ROUTE, SOL);
        assert_eq!(facts.confirmed_leverage(ROUTE, SOL), None, "{bad}");
        assert_eq!(facts.admission(ROUTE, SOL).expect("answered").initial_margin_requirement, None);
    }
}

/// **Each account keeps its own figure, and a stopped engine takes it away**: the next engine under the
/// route key starts with no per-symbol margin rate, so the node must not state one it never confirmed.
#[test]
fn a_figure_belongs_to_one_accounts_engine_and_dies_with_it() {
    let daemon = Arc::new(Daemon::default());
    daemon.confirm(SOL, 10.0);
    let (facts, _peer, _lane) = lease(&daemon);
    facts.admitted(ROUTE, SOL);
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), Some(10.0));
    assert_eq!(
        facts.confirmed_leverage(vike_execution::testing::account_key("binance#ALT"), SOL),
        None,
        "another account's engine"
    );

    facts.engine_stopped(ROUTE);
    assert_eq!(facts.confirmed_leverage(ROUTE, SOL), None);
}

// ---- a symbol quoted in another currency than the account's ----------------------------------------------

const OANDA: &str = "oanda";
const OANDA_KEY: AccountRef = AccountRef::sole_account_of(Venue::Oanda);
const EURGBP: &str = "EURGBP";
const USDJPY: &str = "USDJPY";

/// A registry with the lease registered under the route key `oanda` (a route key's first segment is the venue
/// the rule is judged for), whose session SAYS it converts a quote currency (as `VenueBackendGateway::start_adapter`
/// says it for OANDA's practice account) and whose account-wide ceiling is `capped`.
fn converting_lease(
    daemon: &Arc<Daemon>,
    capped: bool,
) -> (TradeLeaseRegistry, TradePeer, fake_trade_peer::Lane) {
    let peer = gateway(daemon);
    let (session, lane) = open(&peer, "symbol-money-wire-quoted");
    session.convert_quotes(true);
    let facts = TradeLeaseRegistry::default();
    facts.bind_exposure_cap(move |_| capped);
    facts.register(OANDA_KEY, session);
    facts.anchor_currency(OANDA_KEY, Some("USD"));
    (facts, peer, lane)
}

/// **A cross is admitted with its rate, in the orientation the daemon states it** (account units per ONE unit
/// of the quote currency): a pound is worth MORE than a dollar and a yen a fraction of one, and the node
/// forwards the rate as stated, stamps nothing of its own, and reuses it without a round trip inside its
/// freshness. A symbol the daemon does not quote in another currency carries no currency and no rate.
#[test]
fn a_cross_is_admitted_with_its_rate_as_stated_to_an_account_that_converts() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 1_000);
    daemon.quote(USDJPY, "JPY", Some(1.0 / 150.0), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);

    let gbp = facts.admission(OANDA_KEY, EURGBP).expect("a priced cross");
    assert_eq!(
        (gbp.quote_currency.as_ref().map(vike_model::Asset::word), gbp.quote_rate),
        (Some("GBP"), Some(1.35))
    );
    let age = vike_model::now_ms() - gbp.rate_as_of_ms.expect("stamped by the daemon");
    assert!((0..30_000).contains(&age), "a rate asked a moment ago: {age} ms");
    let jpy = facts.admission(OANDA_KEY, USDJPY).expect("a priced cross");
    assert_eq!(jpy.quote_rate.map(f64::to_bits), Some((1.0_f64 / 150.0).to_bits()));
    assert!(jpy.quote_rate < Some(1.0), "a yen is a fraction of a dollar, never 150");

    let asks = daemon.asked().len();
    assert_eq!(facts.admission(OANDA_KEY, EURGBP).expect("kept"), gbp, "reused inside the window");
    assert_eq!(daemon.asked().len(), asks, "no round trip for a rate that is still fresh");
    assert!(
        daemon.quoted_asks.lock().unwrap().iter().all(|asked| *asked),
        "every request said this node converts"
    );

    let plain = facts.admission(OANDA_KEY, "GBPUSD").expect("quoted in the account's currency");
    assert_eq!((plain.quote_currency, plain.quote_rate, plain.rate_as_of_ms), (None, None, None));
}

/// **cTrader is opened by the same rule as OANDA** (a practice account with an account-wide ceiling armed and its
/// currency anchored), in the same orientation (USDJPY on a USD account: a yen is a FRACTION of a dollar), with
/// the SAME refusals in words (no ceiling, no anchor); and a venue the rule does not name (bybit) is refused the
/// same symbol whatever the daemon answers.
#[test]
fn ctrader_is_opened_by_the_same_rule_and_a_venue_with_no_rate_source_is_not() {
    let ctrader_lease = |daemon: &Arc<Daemon>, route: AccountRef, capped: bool, anchored: bool| {
        let peer = gateway(daemon);
        let (session, lane) = open(&peer, "symbol-money-wire-ctrader");
        session.convert_quotes(true);
        let facts = TradeLeaseRegistry::default();
        facts.bind_exposure_cap(move |_| capped);
        facts.register(route, session);
        facts.anchor_currency(route, anchored.then_some("USD"));
        (facts, peer, lane)
    };
    let daemon = Arc::new(Daemon::default());
    daemon.quote(USDJPY, "JPY", Some(1.0 / 150.0), 0);

    let (facts, _peer, _lane) =
        ctrader_lease(&daemon, vike_execution::testing::account_key("ctrader"), true, true);
    let jpy = facts
        .admission(vike_execution::testing::account_key("ctrader"), USDJPY)
        .expect("a priced yen pair");
    assert_eq!(
        (jpy.quote_currency.as_ref().map(vike_model::Asset::word), jpy.quote_rate),
        (Some("JPY"), Some(1.0 / 150.0))
    );
    assert!(jpy.quote_rate < Some(1.0), "a yen is a fraction of a dollar, never 150");

    let (facts, _peer, _lane) =
        ctrader_lease(&daemon, vike_execution::testing::account_key("ctrader"), false, true);
    let why = facts
        .admission(vike_execution::testing::account_key("ctrader"), USDJPY)
        .expect_err("no ceiling")
        .to_string();
    assert!(why.contains("quoted in JPY") && why.contains("exposure ceiling"), "{why}");

    let (facts, _peer, _lane) =
        ctrader_lease(&daemon, vike_execution::testing::account_key("ctrader"), true, false);
    let why = facts
        .admission(vike_execution::testing::account_key("ctrader"), USDJPY)
        .expect_err("no anchor")
        .to_string();
    assert!(why.contains("own currency is not known") && why.contains("NOT admitted"), "{why}");

    let (facts, _peer, _lane) =
        ctrader_lease(&daemon, vike_execution::testing::account_key("bybit"), true, true);
    let why = facts
        .admission(vike_execution::testing::account_key("bybit"), USDJPY)
        .expect_err("no rate source")
        .to_string();
    assert!(
        why.contains("practice accounts of oanda, ctrader, ibkr, dukascopy, ig, fxcm only")
            && why.contains("bybit"),
        "{why}"
    );
}

/// **A node that never said it converts is refused the cross by the daemon's own fence**: nothing changes for
/// an account the rule does not open (every other venue, a live account), because the request never carries
/// `quoted`.
#[test]
fn a_node_that_never_said_it_converts_is_refused_the_cross_by_the_daemons_fence() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = lease(&daemon);
    let why = facts.admission(ROUTE, EURGBP).expect_err("the fence").to_string();
    assert!(why.contains("EURGBP is quoted in GBP"), "{why}");
    assert_eq!(*daemon.quoted_asks.lock().unwrap(), [false]);
}

/// **No rate, no admission, in words**: a daemon that states no rate, a rate that is not a number, a rate past
/// the engine's window and a rate from the node's future each leave the symbol NOT admitted. The first two are
/// answers about the symbol, so they are remembered (a flood of orders is not a flood of lookups); the last two
/// are about the moment, so the next ask goes back to the daemon.
#[test]
fn a_missing_stale_or_future_rate_is_refused_and_only_the_moment_is_asked_again() {
    for (rate, age_ms, words, remembered) in [
        (None, 0, "gave none", true),
        (Some(0.0), 0, "not a positive number", true),
        (Some(1.35), 200_000, "past the 120 s", false),
        (Some(1.35), -60_000, "clocks disagree", false),
    ] {
        let daemon = Arc::new(Daemon::default());
        daemon.quote(EURGBP, "GBP", rate, age_ms);
        let (facts, _peer, _lane) = converting_lease(&daemon, true);
        let why = facts.admission(OANDA_KEY, EURGBP).expect_err(words).to_string();
        assert!(why.contains(words) && why.contains("NOT admitted"), "{words}: {why}");
        let before = daemon.asked().len();
        facts.admission(OANDA_KEY, EURGBP).expect_err("still refused");
        assert_eq!(daemon.asked().len() == before, remembered, "{words}");
    }
}

/// **An account with no ceiling armed is refused the cross, in words, and still trades the pairs quoted in its
/// own currency** (the same answers from the daemon; the rule is the node's).
#[test]
fn an_account_with_no_ceiling_is_refused_the_cross_and_keeps_its_own_currency_pairs() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, false);
    let why = facts.admission(OANDA_KEY, EURGBP).expect_err("no ceiling").to_string();
    assert!(why.contains("quoted in GBP") && why.contains("exposure ceiling"), "{why}");
    facts.admission(OANDA_KEY, "GBPUSD").expect("quoted in the account's own currency");
}

/// **A cross is refused while the account's currency is not anchored**: the venue's account summary was not read
/// at the start (or the daemon predates the field), so the rate cannot be tied to a currency the ledger is in;
/// a pair quoted in the account's own currency is unaffected. A start that anchors it opens the cross, and a
/// stop takes the anchor away again.
#[test]
fn a_cross_is_refused_until_the_accounts_currency_is_anchored() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.anchor_currency(OANDA_KEY, None);
    let why = facts.admission(OANDA_KEY, EURGBP).expect_err("no currency").to_string();
    assert!(why.contains("own currency is not known") && why.contains("NOT admitted"), "{why}");
    facts.admission(OANDA_KEY, "GBPUSD").expect("its own currency needs no anchor");

    // A start that anchors the currency (the venue's word, trimmed and upper-cased) opens the cross...
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.anchor_currency(OANDA_KEY, Some(" usd "));
    assert!(facts.admission(OANDA_KEY, EURGBP).is_ok(), "anchored: the cross is priced");
    // ...and a stop takes the anchor, and the rate kept under it, away.
    facts.engine_stopped(OANDA_KEY);
    let second = gateway(&daemon);
    let (session, _second_lane) = open(&second, "symbol-money-wire-restart");
    session.convert_quotes(true);
    facts.engine_starting(OANDA_KEY, true);
    facts.register(OANDA_KEY, session);
    let why =
        facts.admission(OANDA_KEY, EURGBP).expect_err("the new start set no anchor").to_string();
    assert!(why.contains("own currency is not known"), "a stop took the anchor away: {why}");
}

/// **The rate timer** (one tick): for an ADMITTED symbol the registry holds a rate for, a held position's rate
/// is read again and the fresh admission goes to the core's lane; a symbol nothing is held in is left to the
/// order path; a re-read that fails sends nothing (the engine keeps the rate it has); and a stopped engine
/// takes its symbols out of the timer.
#[test]
fn the_rate_timer_re_reads_a_held_position_and_leaves_the_rest_alone() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    assert!(facts.rated_symbols().is_empty(), "nothing admitted yet");
    facts.admission(OANDA_KEY, EURGBP).expect("priced");
    assert!(facts.rated_symbols().is_empty(), "a look admits nothing");
    facts.admitted(OANDA_KEY, EURGBP);
    assert_eq!(
        facts.rated_symbols(),
        [(vike_execution::testing::account_key(OANDA), EURGBP.to_string())]
    );

    daemon.quote(EURGBP, "GBP", Some(1.36), 0);
    let mut sent = Vec::new();
    assert_eq!(facts.refresh_held_rates(&|_, _| false, &mut |c| sent.push(c)), 0, "not held");
    assert!(sent.is_empty());
    let held = |route: AccountRef, symbol: &str| route == OANDA_KEY && symbol == EURGBP;
    assert_eq!(facts.refresh_held_rates(&held, &mut |c| sent.push(c)), 1);
    match &sent[..] {
        [Command::AdmitSymbol(a)] => {
            assert_eq!((a.route_key.word().as_str(), a.symbol.as_str()), (OANDA, EURGBP));
            assert_eq!(
                (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                (Some("GBP"), Some(1.36))
            );
        }
        other => panic!("one fresh admission, got {other:?}"),
    }

    daemon.quote(EURGBP, "GBP", None, 0);
    assert_eq!(facts.refresh_held_rates(&held, &mut |c| sent.push(c)), 0, "no rate, nothing sent");
    assert_eq!(sent.len(), 1);

    facts.engine_stopped(OANDA_KEY);
    assert!(facts.rated_symbols().is_empty(), "a stopped engine's symbols leave the timer");
}

/// **The timer reads the symbol that waited longest first**, not the alphabetically first: when the venue's own
/// budget runs out part-way down the list (IG answers 12 lookups a minute per account), the symbols that go
/// without are the ones read last time, so the budget rotates. An alphabetical order made the last name lose
/// every tick, its rate went stale and opening orders were denied.
#[test]
fn the_rate_timer_reads_the_longest_waiting_symbol_first() {
    let daemon = Arc::new(Daemon::default());
    for symbol in ["CCCGBP", "AAAGBP", "BBBGBP"] {
        daemon.quote(symbol, "GBP", Some(1.35), 0);
    }
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    // read (and admitted) in this order, which is neither alphabetical nor reverse
    for symbol in ["CCCGBP", "AAAGBP", "BBBGBP"] {
        facts.admission(OANDA_KEY, symbol).expect("priced");
        facts.admitted(OANDA_KEY, symbol);
        std::thread::sleep(Duration::from_millis(5));
    }
    let names = |facts: &TradeLeaseRegistry| -> Vec<String> {
        facts.rated_symbols().into_iter().map(|(_, symbol)| symbol).collect()
    };
    assert_eq!(names(&facts), ["CCCGBP", "AAAGBP", "BBBGBP"], "oldest read first");

    // a tick that only reaches the first symbol (the venue's budget ran out after it) reads it again...
    let mut sent = Vec::new();
    let only_first =
        |_: vike_model::accounts::account_keys::AccountRef, symbol: &str| symbol == "CCCGBP";
    assert_eq!(facts.refresh_held_rates(&only_first, &mut |c| sent.push(c)), 1);
    // ...and it goes to the back, so the next tick starts with the symbols that went without
    assert_eq!(names(&facts), ["AAAGBP", "BBBGBP", "CCCGBP"]);
}

/// **The rate thread** ticks while the symbol is held and ends with the registry (it holds a `Weak`).
#[test]
fn the_rate_thread_sends_while_held_and_ends_with_the_registry() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.admission(OANDA_KEY, EURGBP).expect("priced");
    facts.admitted(OANDA_KEY, EURGBP);
    let facts = Arc::new(facts);
    let (tx, rx) = std::sync::mpsc::channel();
    facts.spawn_rate_refresher(
        Duration::from_millis(30),
        |_, symbol| symbol == EURGBP,
        move |command| {
            let _ = tx.send(command);
        },
    );
    let first = rx.recv_timeout(Duration::from_secs(10)).expect("a tick re-read the rate");
    assert!(matches!(first, Command::AdmitSymbol(a) if a.symbol == EURGBP));
    drop(facts);
    loop {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => panic!("the thread outlived the registry"),
        }
    }
}

// ---- ibkr: the rate's ledger currency, the restored position the boot missed, one thread per venue --------

const IBKR: &str = "ibkr";
const IBKR_KEY: AccountRef = AccountRef::sole_account_of(Venue::Ibkr);
const SAP: &str = "SAP.SMART.EUR";

/// `route`'s lease registered in `facts` against `daemon`'s peer, converting, anchored to USD. The peer and the
/// lane must stay alive with the test.
fn lease_as(
    facts: &TradeLeaseRegistry,
    route: AccountRef,
    daemon: &Arc<Daemon>,
    client: &str,
) -> (TradePeer, fake_trade_peer::Lane) {
    let peer = gateway(daemon);
    let (session, lane) = open(&peer, client);
    session.convert_quotes(true);
    facts.register(route, session);
    facts.anchor_currency(route, Some("USD"));
    (peer, lane)
}

/// **A rate that says it is expressed in another currency than the one the engine was anchored to is NOT used**,
/// whatever its number: the anchor may have come from the journal when the start could not read the account's
/// currency, and an account whose currency changed meanwhile would otherwise be handed rates in a unit its
/// engine does not count in. A rate that states the anchor's own currency is admitted; **an ibkr rate that states
/// NONE is refused too** (finding 3 of the second IBKR currency review: ibkr's gatewayhub always stamps its rate,
/// so a bare one is an answer nobody checked against the anchor), while oanda's, which carries none by design
/// (its `Daemon` here states no ledger), is admitted as before: every oanda test above prices a cross with none.
#[test]
fn a_rate_expressed_in_another_ledger_currency_than_the_anchor_is_refused() {
    for (ledger, refusal) in [
        (Some("EUR"), Some("expressed in EUR")),
        (Some("USD"), None),
        (None, Some("does not say which currency it is expressed in")),
    ] {
        let daemon = Arc::new(Daemon::default());
        daemon.quote(SAP, "EUR", Some(1.10), 0);
        *daemon.ledger.lock().unwrap() = ledger;
        let facts = TradeLeaseRegistry::default();
        facts.bind_exposure_cap(|_| true);
        let (_peer, _lane) = lease_as(&facts, IBKR_KEY, &daemon, "ledger-currency");
        let got = facts.admission(IBKR_KEY, SAP);
        match refusal {
            None => {
                let a = got.unwrap_or_else(|why| panic!("{ledger:?}: {why}"));
                assert_eq!(
                    (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                    (Some("EUR"), Some(1.10))
                );
            }
            Some(words) => {
                let why = got.expect_err("not the anchor's currency").to_string();
                assert!(
                    why.contains(words) && why.contains("anchored to USD"),
                    "{ledger:?}: {why}"
                );
                assert!(why.contains("NOT admitted"), "{why}");
            }
        }
    }
}

/// **A symbol quoted in the account's OWN money is held to the gatewayhub's stamp too** (review 2, HIGH-1): the
/// engine was anchored to USD (stated, or only ASSUMED when the start's read failed: the door cannot tell), and the
/// gatewayhub now answers in EUR. A pair "in the account's own money" carries no rate, so the node would book its
/// EUR-valued notional and P/L as dollars; the answer says which ledger it is in, and a ledger that is not the
/// engine's is refused in words, like a rate would be. An answer in the engine's own currency, one that states
/// none (an older daemon) and an engine with no anchor at all (nothing to compare with) are admitted as before.
#[test]
fn a_symbol_in_the_accounts_own_money_is_refused_when_the_gatewayhub_states_another_ledger() {
    let daemon = Arc::new(Daemon::default());
    for (ledger, anchor, refused) in [
        (Some("EUR"), Some("USD"), true),
        (Some("eur"), Some("USD"), true),
        (Some("USD"), Some("USD"), false),
        (Some("usd "), Some("USD"), false),
        (None, Some("USD"), false),
        (Some("EUR"), None, false),
    ] {
        *daemon.ledger.lock().unwrap() = ledger;
        let (facts, _peer, _lane) = converting_lease(&daemon, true);
        facts.anchor_currency(OANDA_KEY, anchor);
        let got = facts.admission(OANDA_KEY, "GBPUSD");
        if refused {
            let why = got.expect_err("another ledger than the engine's").to_string();
            for words in ["expressed in", "anchored to USD", "NOT admitted"] {
                assert!(why.contains(words), "{ledger:?}: {words} in: {why}");
            }
        } else {
            got.unwrap_or_else(|why| panic!("{ledger:?} / {anchor:?}: {why}"));
        }
    }
}

/// **An anchor taken from the JOURNAL is not trusted by a venue whose rates do not state their ledger**
/// (`anchor_unconfirmed`): the owner may have re-pointed the account to another currency since the journal was
/// written, and an unstamped rate would be booked in a unit nobody checked. oanda's daemon here states none, so the
/// cross is refused in words naming the journal and the way out; a rate that does state the ledger is held to the
/// anchor as ever (the same currency admits, another is refused); and a start that STATES the currency
/// (`anchor_currency`) lifts the doubt, the cross being priced as before.
#[test]
fn a_journaled_anchor_admits_no_cross_that_nothing_confirms() {
    // (A fresh registry per case: an answer, and a definitive refusal, are kept for a while.)
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let case = |ledger: Option<&'static str>, stated: bool| {
        *daemon.ledger.lock().unwrap() = ledger;
        let (facts, peer, lane) = converting_lease(&daemon, true);
        if stated {
            facts.anchor_currency(OANDA_KEY, Some("USD"));
        } else {
            facts.anchor_unconfirmed(OANDA_KEY, Some("USD"));
        }
        let got = facts.admission(OANDA_KEY, EURGBP);
        (got, facts, peer, lane)
    };

    let (got, facts, _peer, _lane) = case(None, false);
    let why = got.expect_err("an unconfirmed anchor, an unstamped rate").to_string();
    for words in ["does not say which currency", "anchored to USD", "journal", "NOT admitted"] {
        assert!(why.contains(words), "{words} in: {why}");
    }
    facts.admission(OANDA_KEY, "GBPUSD").expect("its own currency needs no anchor");

    // A rate that states its ledger is checked against the anchor, whatever the anchor's origin.
    let (got, _facts, _peer, _lane) = case(Some("USD"), false);
    got.expect("the stamp confirms the journal's currency");
    let (got, _facts, _peer, _lane) = case(Some("EUR"), false);
    assert!(got.expect_err("another ledger").to_string().contains("expressed in EUR"));

    // The venue's own statement at a start (`anchor_currency`) is not in doubt: the unstamped rate is priced.
    let (got, _facts, _peer, _lane) = case(None, true);
    got.expect("a stated currency anchors as before");
}

/// **A lease the engine's mount fence declined to anchor refuses a cross in the fence's words, not "the currency is
/// not known"** (`note_unanchorable_mount`): the venue DID state the account's currency, and the engine is mounted
/// on a symbol quoted in another money, so no rate can be tied to its ledger. The start that follows (which
/// anchors, or states nothing) replaces the words.
#[test]
fn a_cross_on_an_account_whose_mount_is_not_its_money_is_refused_in_the_fences_words() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.anchor_currency(OANDA_KEY, None);
    facts.note_unanchorable_mount(
        OANDA_KEY,
        "the engine is mounted on `USDJPY`, quoted in JPY, which its ledger books at par, and the account's \
         money is USD: the ledger is not USD"
            .to_string(),
    );
    let why = facts.admission(OANDA_KEY, EURGBP).expect_err("a fenced mount").to_string();
    for words in ["quoted in GBP", "NOT admitted", "`USDJPY`", "the ledger is not USD"] {
        assert!(why.contains(words), "{words} in: {why}");
    }
    assert!(
        why.contains(
            "and is NOT admitted: this account's ledger is not anchored to its currency, so no \
             rate can be tied to it: the engine is mounted on `USDJPY`"
        ),
        "the fence's words, not the generic ones: {why}"
    );

    // A later start that anchors the currency clears the words.
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.anchor_currency(OANDA_KEY, None);
    facts.note_unanchorable_mount(OANDA_KEY, "a fence".to_string());
    facts.anchor_currency(OANDA_KEY, Some("USD"));
    facts.admission(OANDA_KEY, EURGBP).expect("anchored again: the cross is priced");
}

/// **The timer re-admits a restored foreign-quoted position the boot missed, and from then on rates it the
/// ordinary way.** The journal said the engine held `SAP.SMART.EUR`; the boot's pass and its retries failed (the
/// data lane refused the dial), so the registry holds no answer for it and the ordinary pass never lists it. A
/// held one is healed at the next tick (lookup, `AdmitSymbol`, the daemon told), a one nothing is held in is
/// left alone.
#[test]
fn the_timer_re_admits_a_restored_position_the_boot_missed() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(SAP, "EUR", Some(1.10), 0);
    *daemon.ledger.lock().unwrap() = Some("USD");
    let facts = TradeLeaseRegistry::default();
    facts.bind_exposure_cap(|_| true);
    let (_peer, _lane) = lease_as(&facts, IBKR_KEY, &daemon, "missed-restore");
    facts.note_journaled_foreign(IBKR_KEY, &[(SAP.to_string(), "EUR".to_string())]);
    assert!(facts.rated_symbols().is_empty(), "the boot rated nothing");

    let mut sent = Vec::new();
    let nothing_held = |_: vike_model::accounts::account_keys::AccountRef, _: &str| false;
    assert_eq!(facts.refresh_held_rates(&nothing_held, &mut |c| sent.push(c)), 0);
    assert!(daemon.asked().is_empty(), "a symbol nothing is held in is not asked about");

    let held = |route: AccountRef, symbol: &str| route == IBKR_KEY && symbol == SAP;
    assert_eq!(facts.refresh_held_rates(&held, &mut |c| sent.push(c)), 1);
    match &sent[..] {
        [Command::AdmitSymbol(a)] => {
            assert_eq!((a.route_key.word().as_str(), a.symbol.as_str()), (IBKR, SAP));
            assert_eq!(
                (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                (Some("EUR"), Some(1.10))
            );
        }
        other => panic!("one fresh admission, got {other:?}"),
    }
    assert_eq!(
        facts.rated_symbols(),
        [(vike_execution::testing::account_key(IBKR), SAP.to_string())],
        "rated from now on"
    );
}

const ASML: &str = "ASML.SMART.EUR";

/// **The timer tries ONE owed symbol per venue per tick and backs each failing one off** (finding 5 of the second
/// IBKR currency review): two restored positions the boot missed whose rate cannot be had (the daemon's rate is
/// stale on arrival, a failure of the moment that is asked again each try) cost ONE ask per tick, not one each; a
/// symbol that just failed is not tried again before its wait has run, and the wait doubles; and once the rate
/// can be had both heal, one per tick, and cost nothing more.
#[test]
fn the_timer_tries_one_owed_symbol_per_tick_and_backs_each_failure_off() {
    let daemon = Arc::new(Daemon::default());
    for name in [SAP, ASML] {
        daemon.quote(name, "EUR", Some(1.10), 200_000);
    }
    *daemon.ledger.lock().unwrap() = Some("USD");
    let facts = TradeLeaseRegistry::default();
    facts.bind_exposure_cap(|_| true);
    // Seconds, not 500 ms: each "not yet" below is read inside a wait that a loaded box's slow ticks must not outrun.
    let first = Duration::from_secs(2);
    facts.set_owed_retry_first(first);
    let (_peer, _lane) = lease_as(&facts, IBKR_KEY, &daemon, "owed-backoff");
    facts.note_journaled_foreign(
        IBKR_KEY,
        &[(SAP.to_string(), "EUR".to_string()), (ASML.to_string(), "EUR".to_string())],
    );
    let held = |_: vike_model::accounts::account_keys::AccountRef, _: &str| true;
    let mut sent = Vec::new();
    let mut tick =
        |facts: &TradeLeaseRegistry| facts.refresh_held_rates(&held, &mut |c| sent.push(c));
    let asked = |daemon: &Daemon| daemon.asked().len();

    tick(&facts);
    assert_eq!(asked(&daemon), 1, "one owed symbol on the first tick, not both");
    tick(&facts);
    assert_eq!(asked(&daemon), 2, "the other one on the next");
    tick(&facts);
    assert_eq!(asked(&daemon), 2, "both are in their backoff: nothing is asked");

    std::thread::sleep(first + Duration::from_millis(200));
    tick(&facts);
    tick(&facts);
    assert_eq!(asked(&daemon), 4, "after the first wait each is tried again, one per tick");
    tick(&facts);
    std::thread::sleep(first + Duration::from_millis(200));
    tick(&facts);
    assert_eq!(
        asked(&daemon),
        4,
        "the second wait is twice the first: a first and a bit is not enough"
    );

    // The rate can be had now: once their waits have run the symbols are re-admitted, one per tick, and are rated
    // from then on (the ordinary pass keeps them, so no owed state is left for them).
    for name in [SAP, ASML] {
        daemon.quote(name, "EUR", Some(1.10), 0);
    }
    std::thread::sleep(first + Duration::from_secs(1));
    tick(&facts);
    assert_eq!(facts.rated_symbols().len(), 1, "one symbol healed on the first tick");
    tick(&facts);
    assert_eq!(facts.rated_symbols().len(), 2, "the other on the next");
}

/// **One venue's slow rate read does not delay another's**: the tick reads each venue's symbols on a thread of
/// its own, so two venues that each take 3 s to answer cost the tick about 3 s, not 6 (seconds, so the bound between
/// the two has room for a loaded box on both sides). (Serial, an IBKR gateway that takes seconds per quiet pair would
/// push oanda's re-read past the engine's 120 s window.)
#[test]
fn a_slow_venue_does_not_delay_another_venues_rate_read() {
    let ibkr = Arc::new(Daemon::default());
    ibkr.quote(SAP, "EUR", Some(1.10), 0);
    *ibkr.ledger.lock().unwrap() = Some("USD");
    let oanda = Arc::new(Daemon::default());
    oanda.quote(EURGBP, "GBP", Some(1.35), 0);
    let facts = TradeLeaseRegistry::default();
    facts.bind_exposure_cap(|_| true);
    let (_peer_a, _lane_a) = lease_as(&facts, IBKR_KEY, &ibkr, "slow-ibkr");
    let (_peer_b, _lane_b) = lease_as(&facts, OANDA_KEY, &oanda, "slow-oanda");
    facts.admission(IBKR_KEY, SAP).expect("priced");
    facts.admitted(IBKR_KEY, SAP);
    facts.admission(OANDA_KEY, EURGBP).expect("priced");
    facts.admitted(OANDA_KEY, EURGBP);
    assert_eq!(facts.rated_symbols().len(), 2);

    for daemon in [&ibkr, &oanda] {
        daemon.delay_ms.store(3_000, Ordering::SeqCst);
    }
    let mut sent = Vec::new();
    let began = std::time::Instant::now();
    let count = facts.refresh_held_rates(&|_, _| true, &mut |c| sent.push(c));
    let took = began.elapsed();
    assert_eq!(count, 2, "both venues were re-read");
    assert!(took < Duration::from_millis(4_500), "one thread per venue: {took:?} for 2 x 3 s");
    let mut symbols: Vec<&str> = sent
        .iter()
        .map(|c| match c {
            Command::AdmitSymbol(a) => a.symbol.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    // Sent as each venue's thread finishes: two that finish together arrive in either order.
    symbols.sort_unstable();
    assert_eq!(symbols, [EURGBP, SAP]);
}

/// A tick over a held ibkr symbol (rated) and a held oanda cross, ibkr answering after `ibkr_ms` and oanda at once.
fn two_venues_held(
    ibkr_ms: u64,
) -> (Arc<TradeLeaseRegistry>, Vec<(TradePeer, fake_trade_peer::Lane)>) {
    let ibkr = Arc::new(Daemon::default());
    ibkr.quote(SAP, "EUR", Some(1.10), 0);
    *ibkr.ledger.lock().unwrap() = Some("USD");
    let oanda = Arc::new(Daemon::default());
    oanda.quote(EURGBP, "GBP", Some(1.35), 0);
    let facts = TradeLeaseRegistry::default();
    facts.bind_exposure_cap(|_| true);
    let peers = vec![
        lease_as(&facts, IBKR_KEY, &ibkr, "held-ibkr"),
        lease_as(&facts, OANDA_KEY, &oanda, "held-oanda"),
    ];
    facts.admission(IBKR_KEY, SAP).expect("priced");
    facts.admitted(IBKR_KEY, SAP);
    facts.admission(OANDA_KEY, EURGBP).expect("priced");
    facts.admitted(OANDA_KEY, EURGBP);
    ibkr.delay_ms.store(ibkr_ms, Ordering::SeqCst);
    (Arc::new(facts), peers)
}

/// **A venue's rates reach the engine the moment its thread finishes, not when the slowest venue's has**
/// (finding 2 of the second IBKR currency review): with ibkr taking 3 s, oanda's fresh admission is handed to
/// `send` at once, 2 s or more BEFORE ibkr's (a second of room for a starved oanda read). Joined before sending,
/// oanda's rate waited for ibkr's read and an oanda row could cross the engine's 120 s limit behind a silent IBKR link.
#[test]
fn a_venues_rates_are_sent_the_moment_its_thread_finishes() {
    let (facts, _peers) = two_venues_held(3_000);
    let mut sent: Vec<(std::time::Instant, String)> = Vec::new();
    let count = facts.refresh_held_rates(&|_, _| true, &mut |c| match c {
        Command::AdmitSymbol(a) => sent.push((std::time::Instant::now(), a.symbol.clone())),
        other => panic!("{other:?}"),
    });
    assert_eq!(count, 2);
    let at = |symbol: &str| sent.iter().find(|(_, s)| s == symbol).expect("sent").0;
    assert!(
        at(SAP) - at(EURGBP) >= Duration::from_secs(2),
        "oanda was sent {:?} before ibkr (ibkr takes 3 s)",
        at(SAP) - at(EURGBP)
    );
}

/// **The ticks keep a fixed rate**: a tick that takes 1 s with the timer set to 2 s delivers every 2 s, not every
/// 3 s (the wait is the remainder of the period, not a whole period after the tick). Seconds, so the bound between
/// the two leaves a loaded box half a second a period.
#[test]
fn the_rate_timer_keeps_a_fixed_rate_whatever_a_tick_costs() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    daemon.delay_ms.store(1_000, Ordering::SeqCst);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.admission(OANDA_KEY, EURGBP).expect("priced");
    facts.admitted(OANDA_KEY, EURGBP);
    let facts = Arc::new(facts);
    let (tx, rx) = std::sync::mpsc::channel();
    facts.spawn_rate_refresher(
        Duration::from_secs(2),
        |_, symbol| symbol == EURGBP,
        move |_| {
            let _ = tx.send(std::time::Instant::now());
        },
    );
    let arrivals: Vec<std::time::Instant> = (0..4)
        .map(|_| rx.recv_timeout(Duration::from_secs(20)).expect("a tick delivered"))
        .collect();
    let mean = (arrivals[3] - arrivals[0]) / 3;
    assert!(
        mean < Duration::from_millis(2_500),
        "a tick every {mean:?}: the period stretched by the tick's own cost (3 s) instead of holding 2 s"
    );
}

/// **The timer does not run inside the boot window**: a tick there would take the boot bound for its asks and could
/// mark a route key `missed` for the boot's remaining symbols. It ticks as soon as the window closes.
#[test]
fn the_rate_timer_waits_out_the_boot_window() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURGBP, "GBP", Some(1.35), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    facts.admission(OANDA_KEY, EURGBP).expect("priced");
    facts.admitted(OANDA_KEY, EURGBP);
    facts.set_boot_wait(Duration::from_secs(5));
    let facts = Arc::new(facts);
    let window = facts.begin_boot();
    let (tx, rx) = std::sync::mpsc::channel();
    facts.spawn_rate_refresher(
        Duration::from_millis(30),
        |_, symbol| symbol == EURGBP,
        move |command| {
            let _ = tx.send(command);
        },
    );
    assert!(
        rx.recv_timeout(Duration::from_millis(700)).is_err(),
        "no tick ran while the boot window was open"
    );
    drop(window);
    let first =
        rx.recv_timeout(Duration::from_secs(20)).expect("a tick ran once the window closed");
    assert!(matches!(first, Command::AdmitSymbol(a) if a.symbol == EURGBP));
}

/// **One slow venue does not delay another venue's NEXT tick** (A53): the timer hands each venue's share to that
/// venue's long-lived worker and goes on. ibkr's read takes 4 s here and the timer ticks every 100 ms, so oanda is
/// read on every tick, four times long before ibkr's single read comes back (counted as the reads come, not over a
/// fixed window a starved timer could spend on fewer ticks). With the old tick, which joined every venue's thread
/// before the next began, oanda was read once in that time.
#[test]
fn a_slow_venue_does_not_delay_another_venues_next_tick() {
    let (facts, _peers) = two_venues_held(4_000);
    let (tx, rx) = std::sync::mpsc::channel();
    facts.spawn_rate_refresher(
        Duration::from_millis(100),
        |_, _| true,
        move |command| {
            if let Command::AdmitSymbol(a) = command {
                let _ = tx.send(a.symbol.clone());
            }
        },
    );
    let mut sent: Vec<String> = Vec::new();
    let read_four = wait_until(Duration::from_millis(3_500), || {
        sent.extend(rx.try_iter());
        sent.iter().filter(|s| *s == EURGBP).count() >= 4
    });
    let oanda = sent.iter().filter(|s| *s == EURGBP).count();
    assert!(read_four, "oanda was read {oanda} times while ibkr was stuck: {sent:?}");
    assert!(!sent.iter().any(|s| s == SAP), "ibkr's read takes 4 s: {sent:?}");
}

// ---- the engine's OWN symbol booked through a rate (decision 0183, the mounted-symbol amendment) -------------------

const EURUSD: &str = "EURUSD";

/// A converting lease of a EUR account (`oanda`'s route, as above) whose engine is mounted on the USD-quoted
/// `EURUSD`, noted as a foreign mount the way `VenueBackendGateway::start_adapter` notes it after anchoring the ledger.
fn eur_mount_lease(daemon: &Arc<Daemon>) -> (TradeLeaseRegistry, TradePeer, fake_trade_peer::Lane) {
    let (facts, peer, lane) = converting_lease(daemon, true);
    facts.anchor_currency(OANDA_KEY, Some("EUR"));
    facts.note_foreign_mount(OANDA_KEY, EURUSD, "USD");
    (facts, peer, lane)
}

/// **The mount timer rates a declared mount at its start and then once per period**: the first tick reads the
/// venue's facts for the mounted symbol and hands the fresh admission (the quote currency and the rate EUR per
/// USD) to the core's lane; the next tick, inside the period, reads nothing. The read is a LOOK (`probe`): the
/// mount is the engine's own symbol, so nothing is committed to the daemon and the registry's admitted set stays
/// empty (no slot of the engine's sixteen, no price lane).
#[test]
fn the_mount_timer_rates_a_declared_mount_once_a_period_and_commits_nothing() {
    let daemon = Arc::new(Daemon::default());
    let rate = 1.0 / 1.16;
    daemon.quote(EURUSD, "USD", Some(rate), 0);
    let (facts, _peer, _lane) = eur_mount_lease(&daemon);

    let mut sent = Vec::new();
    assert_eq!(facts.rate_foreign_mounts(&mut |c| sent.push(c)), 1, "due at once");
    match &sent[..] {
        [Command::AdmitSymbol(a)] => {
            assert_eq!((a.route_key.word().as_str(), a.symbol.as_str()), (OANDA, EURUSD));
            assert_eq!(
                (a.quote_currency.as_ref().map(vike_model::Asset::word), a.quote_rate),
                (Some("USD"), Some(rate))
            );
        }
        other => panic!("one fresh admission of the mount, got {other:?}"),
    }
    assert_eq!(facts.rate_foreign_mounts(&mut |c| sent.push(c)), 0, "not due again for a period");
    assert_eq!(sent.len(), 1);
    assert_eq!(daemon.asked(), [(EURUSD.to_string(), true)], "one look, no commit");

    // the door's own admission of the mount (a re-rate ahead of an order) is no admission: nothing committed
    facts.admitted(OANDA_KEY, EURUSD);
    assert_eq!(daemon.asked().len(), 1, "the daemon was told nothing");
    assert!(facts.rated_symbols().is_empty(), "the held-position timer does not list the mount");
}

/// **A failed read keeps the rate the engine has and is tried again soon; a venue that no longer states the mount's
/// currency sends nothing**: no rate is no admission (the engine would fail closed anyway), the failure is retried
/// after its own pause rather than on every tick, and an answer in another currency than the declared one is not
/// forwarded.
#[test]
fn the_mount_timer_sends_nothing_without_a_usable_rate_and_retries_after_a_pause() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURUSD, "USD", None, 0);
    let (facts, _peer, _lane) = eur_mount_lease(&daemon);
    let mut sent = Vec::new();
    assert_eq!(facts.rate_foreign_mounts(&mut |c| sent.push(c)), 0, "the daemon states no rate");
    assert!(sent.is_empty());
    let asked = daemon.asked().len();
    assert_eq!(facts.rate_foreign_mounts(&mut |c| sent.push(c)), 0);
    assert_eq!(daemon.asked().len(), asked, "a failed read is not repeated on the next tick");

    // the venue now quotes the mount in another currency than the one it was declared in
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURUSD, "GBP", Some(1.17), 0);
    let (facts, _peer, _lane) = eur_mount_lease(&daemon);
    assert_eq!(
        facts.rate_foreign_mounts(&mut |c| sent.push(c)),
        0,
        "another currency is not forwarded"
    );
    assert!(sent.is_empty());
}

/// **A mount that is not booked through a rate is never rated, and a new start or a stop forgets one**: an account
/// that never noted a foreign mount costs the timer nothing (every USD account), a new start decides afresh
/// (`anchor_currency`), and a stopped engine's mount dies with it.
#[test]
fn only_a_noted_mount_is_rated_and_a_new_start_or_a_stop_forgets_it() {
    let daemon = Arc::new(Daemon::default());
    daemon.quote(EURUSD, "USD", Some(1.0 / 1.16), 0);
    let (facts, _peer, _lane) = converting_lease(&daemon, true);
    let mut sent = Vec::new();
    assert_eq!(facts.rate_foreign_mounts(&mut |c| sent.push(c)), 0, "no mount noted, nothing read");
    assert!(daemon.asked().is_empty());

    facts.note_foreign_mount(OANDA_KEY, EURUSD, "USD");
    facts.anchor_currency(OANDA_KEY, Some("USD"));
    assert_eq!(
        facts.rate_foreign_mounts(&mut |c| sent.push(c)),
        0,
        "a start that books its mount at par drops the earlier note"
    );

    facts.note_foreign_mount(OANDA_KEY, EURUSD, "USD");
    facts.engine_stopped(OANDA_KEY);
    assert_eq!(
        facts.rate_foreign_mounts(&mut |c| sent.push(c)),
        0,
        "a stopped engine has no mount"
    );
    assert!(sent.is_empty() && daemon.asked().is_empty());
}

/// **The door re-rates the engine's own symbol only when the engine's rate has aged** (`SymbolAdmitter::own_symbol_rate`):
/// a published rate row for the mount's currency that is fresh (not stale, under `RATE_FRESH_FOR`) is left alone, one
/// that is missing, stale or old is re-read and handed back as an admission, and a symbol that is not the noted mount
/// is never asked about.
#[test]
fn the_door_re_rates_the_engines_own_symbol_only_when_its_rate_has_aged() {
    use vike_execution::{QuoteRateView, VenueBlock};
    let daemon = Arc::new(Daemon::default());
    let rate = 1.0 / 1.16;
    daemon.quote(EURUSD, "USD", Some(rate), 0);
    let (facts, _peer, _lane) = eur_mount_lease(&daemon);
    let now = vike_model::now_ms();
    let engine_with = |row: Option<(i64, bool)>| VenueBlock {
        route_key: OANDA_KEY,
        symbol: EURUSD.into(),
        quote_rates: row
            .map(|(as_of_ms, stale)| QuoteRateView {
                currency: "USD".into(),
                rate,
                as_of_ms,
                stale,
                held: false,
            })
            .into_iter()
            .collect(),
        ..Default::default()
    };

    assert_eq!(
        facts.own_symbol_rate(OANDA_KEY, EURUSD, &engine_with(Some((now - 1_000, false)))),
        None,
        "a fresh rate is left alone"
    );
    assert!(daemon.asked().is_empty(), "and costs no round trip");
    for aged in [None, Some((now - 1_000, true)), Some((now - 60_000, false))] {
        let a = facts
            .own_symbol_rate(OANDA_KEY, EURUSD, &engine_with(aged))
            .unwrap_or_else(|| panic!("{aged:?}: an aged rate is renewed"));
        assert_eq!(
            (
                a.symbol.as_str(),
                a.quote_currency.as_ref().map(vike_model::Asset::word),
                a.quote_rate
            ),
            (EURUSD, Some("USD"), Some(rate))
        );
    }
    assert_eq!(
        facts.own_symbol_rate(OANDA_KEY, "GBPUSD", &engine_with(None)),
        None,
        "only the engine's own symbol"
    );
}
