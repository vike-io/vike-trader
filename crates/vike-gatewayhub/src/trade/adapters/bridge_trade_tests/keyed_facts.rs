//! The symbol facts looked up one key at a time with the account's own login (ig, ibkr) and dukascopy's from its sidecar's list, with the mount.

use super::*;

/// **ig's facts are read with the account's own login, for a `demo` account only**: a `live` or `paper`
/// account is refused (the adapter reaches the demo gateway alone), an account with no credentials is
/// refused in words before any login is attempted (nothing is dialled, and the public list, a trap here,
/// is never asked), and a build with no ig row answers the default.
#[test]
fn ig_symbol_facts_come_from_the_accounts_own_login() {
    const EPIC: &str = "CS.D.EURUSD.MINI.IP";
    let lane = facts_lane(&IG_REG);
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why = lane.symbol_facts(account_key("ig"), tier, EPIC).expect_err("not demo");
        assert!(why.reason.contains("demo gateway only"), "{tier:?}: {why}");
    }
    let none = lane.symbol_facts(account_key("ig"), AccountTier::Demo, EPIC).expect_err("no key");
    assert_eq!(
        none,
        super::symbol_facts::verdict(IG_HOLDS_NO_CREDENTIALS),
        "no credentials: refused before a login, asked of nothing"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts(account_key("ig"), AccountTier::Demo, EPIC)
        .expect_err("no ig row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
}

/// **The converting ask of ig has the same gates as the plain one** (decision 0183): a `live` or `paper`
/// account is refused (the adapter reaches the demo gateway alone), an account with no credentials is refused
/// in words before any login, and a build with no ig row answers the default. The currency the venue states
/// for the account is read through the same gates: with none of them met it is `None`, never a guess.
#[test]
fn ig_quoted_facts_and_the_accounts_currency_have_the_same_gates_as_the_plain_ask() {
    const EPIC: &str = "CS.D.USDJPY.MINI.IP";
    let lane = facts_lane(&IG_REG);
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why = lane.symbol_facts_quoted(account_key("ig"), tier, EPIC).expect_err("not demo");
        assert!(why.reason.contains("demo gateway only"), "{tier:?}: {why}");
        assert_eq!(lane.account_currency(account_key("ig"), tier, &start_reading_currency()), None);
    }
    let demo = account_key("ig");
    let none = lane.symbol_facts_quoted(demo, AccountTier::Demo, EPIC).expect_err("no key");
    assert_eq!(
        none,
        super::symbol_facts::verdict(IG_HOLDS_NO_CREDENTIALS),
        "no credentials: refused before a login, asked of nothing"
    );
    assert_eq!(
        lane.account_currency(demo, AccountTier::Demo, &start_reading_currency()),
        None,
        "no credentials: no currency, never a default"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts_quoted(demo, AccountTier::Demo, EPIC)
        .expect_err("no ig row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
    // a venue with no rate source is answered exactly what its plain ask says
    let ctrader = account_key("ctrader");
    assert_eq!(
        facts_lane(&SPEAKS_REG).symbol_facts_quoted(ctrader, AccountTier::Demo, "EURGBP"),
        facts_lane(&SPEAKS_REG).symbol_facts(ctrader, AccountTier::Demo, "EURGBP")
    );
}

/// **An IG account in another currency than USD is told to the node AS WHAT IT IS**, like every venue's: the node
/// converts for it (its ledger is the account's money, the mounted EUR/USD epic is declared quoted in USD and rated
/// by this lane's facts), where it used to refuse to run it. Telling nothing would leave the node unable to tell
/// "not read" from "not USD". A dollar account is told; oanda's own statement is passed through whatever it is; a
/// failed read tells nothing.
#[test]
fn an_ig_account_in_another_currency_is_told_as_it_is() {
    use super::bridge_trade::told_currency;
    let read = |text: &str| Ok(text.to_string());
    assert_eq!(told_currency("ig", "a", read("USD")), Some("USD".to_string()));
    assert_eq!(told_currency("ig", "a", read("GBP")), Some("GBP".to_string()), "told, not hidden");
    assert_eq!(told_currency("ig", "a", read("JPY")), Some("JPY".to_string()));
    assert_eq!(told_currency("oanda", "a", read("GBP")), Some("GBP".to_string()));
    assert_eq!(told_currency("ig", "a", Err("ig login: timeout".to_string())), None);
    assert_eq!(told_currency("oanda", "a", Err("no".to_string())), None);
}

/// **A currency read is bounded**: oanda's `GET /summary` is asked again on a same-start re-ask (a reconnect after
/// a failed first read, or onto an adapter a restore installed) on the lease reader thread under the session's
/// adapter lock, and used to wait for the shared agent's 30 s. A read that answers in time is its answer; one that
/// does not is an error naming the wait, in about the wait, whatever the read goes on to do.
#[test]
fn a_currency_read_is_waited_on_for_its_bound_and_no_longer() {
    use super::bridge_trade::read_within;
    use std::time::{Duration, Instant};
    let quick =
        read_within(Duration::from_secs(5), "account-currency read", || Ok("GBP".to_string()));
    assert_eq!(quick, Ok("GBP".to_string()));
    let failed = read_within(Duration::from_secs(5), "account-currency read", || {
        Err::<String, _>("oanda: 401".to_string())
    });
    assert_eq!(failed, Err("oanda: 401".to_string()), "the venue's own failure passes through");
    let began = Instant::now();
    let slow = read_within(Duration::from_millis(100), "account-currency read", || {
        std::thread::sleep(Duration::from_secs(3));
        Ok("GBP".to_string())
    });
    let why = slow.expect_err("too slow");
    assert!(
        why.contains("account-currency read") && why.contains("did not answer within"),
        "{why}"
    );
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "the wait is the bound: {:?}",
        began.elapsed()
    );
}
/// **ibkr's facts come from the account's own gateway, never the public list**: a tier other than `demo` is
/// refused by name, an account with no `ACCOUNT` field looks nothing up (nothing is dialled), a build with no
/// ibkr row answers the default. A name the grammar refuses is refused before any dial.
#[cfg(feature = "ibkr")]
#[test]
fn ibkr_symbol_facts_come_from_the_accounts_own_gateway() {
    let lane = facts_lane(&IBKR_REG);
    let live = lane.symbol_facts(account_key("ibkr"), AccountTier::Live, "AAPL");
    assert!(live.expect_err("live").reason.contains("`demo` account only"));
    let none = lane
        .symbol_facts(account_key("ibkr"), AccountTier::Demo, "AAPL")
        .expect_err("no account field");
    assert_eq!(
        none,
        super::symbol_facts::verdict(
            "ibkr: this account holds no usable ACCOUNT field (or its gateway rows or addresses do \
             not load), so no stock is looked up for it"
        ),
        "no account field: refused before a dial, asked of nothing"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts(account_key("ibkr"), AccountTier::Demo, "AAPL")
        .expect_err("no ibkr row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
}

/// **An account-credentialed lookup asks the registry's row first** (`with_lookup_inputs`, five copies until it
/// was one): a build with no row for the venue answers the default before any account or credential is read. An
/// account name that does not parse never reaches the lane: the wire's decode refuses it (`AccountLabel`'s serde).
#[test]
fn every_credentialed_lookup_asks_the_registry_row_first() {
    // ig's USER name of its EUR/USD Mini epic (decision 0290; the owner's ig names of 2026-11-17).
    for (venue, symbol) in [
        ("alpaca", "AAPL"),
        ("ctrader", "EURUSD"),
        ("oanda", "GBPUSD"),
        ("ig", "EURUSD"),
        ("ibkr", "AAPL"),
    ] {
        let absent = facts_lane(&SPEAKS_REG)
            .symbol_facts(account_key(&format!("{venue}#ALT")), AccountTier::Demo, symbol)
            .expect_err("no row");
        assert_eq!(
            absent,
            super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED),
            "{venue}: the row is asked first"
        );
    }
}
/// The account's instrument list a dukascopy sidecar states at its login, put on the process's bus (the one
/// `TradeLaneBridge::dukascopy_symbol_facts` reads): the bridge's recorded-shape fixture; and the kept list the datahub
/// keeps of it, which turns the node's user name into the row's wire name (decision 0290).
fn dukascopy_list_stated() {
    vike_dukascopy::feed::process_bus().set_instrument_list(vike_dukascopy::test_support::listed());
    vike_dukascopy::test_support::hold_kept_list_for_tests();
}

/// **dukascopy's facts are the account's list's, as the sidecar stated it, never the public list and never a dial**:
/// the grid of a USD-quoted pair comes back whatever the (trap) public list would say, another quote currency, a CFD
/// and a name the list lacks are each refused by name, a tier other than `demo` is refused, and a build with no
/// dukascopy row answers the default.
#[test]
fn dukascopy_symbol_facts_come_from_the_accounts_list() {
    dukascopy_list_stated();
    let lane = facts_lane(&DUKASCOPY_REG);
    let demo =
        |symbol: &str| lane.symbol_facts(account_key("dukascopy"), AccountTier::Demo, symbol);
    let facts = demo("EURUSD").expect("a USD-quoted pair");
    assert_eq!(facts.properties.tick_size, 0.00001);
    assert_eq!((facts.properties.step_size, facts.properties.min_qty), (1000.0, 1000.0));
    assert_eq!(facts.contract_value, None, "linear: a unit of quantity is a unit of the base");
    assert!(demo("USDJPY").expect_err("quote").reason.contains("quoted in JPY"));
    // a metal or a CFD needs the venue's own terms, which only the converting lane reads from the sidecar
    for symbol in ["AAPL.CFD", "XAUUSD"] {
        assert!(demo(symbol).expect_err("terms").reason.contains("the venue's own"), "{symbol}");
    }
    // a name no kept row answers (the wire name, the SDK's enum-style one, a pair the list lacks): a verdict in words
    for symbol in ["AAPL.US/USD", "AAPLUSUSD", "GBPNOK"] {
        let why = demo(symbol).expect_err("no row");
        assert_eq!(why.code, SymbolPropertiesRefusalCode::Verdict, "{symbol}: {why}");
        assert!(why.reason.contains("carries no row"), "{symbol}: {why}");
    }
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why = lane.symbol_facts(account_key("dukascopy"), tier, "EURUSD").expect_err("tier");
        assert!(why.reason.contains("`demo` account only"), "{tier:?}: {why}");
    }
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts(account_key("dukascopy"), AccountTier::Demo, "EURUSD")
        .expect_err("no dukascopy row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
}

/// **A node that converts is answered by the same lane, and every state that cannot convert is the unconverting
/// answer, word for word** (decision 0183): a `live` or `paper` tier is the tier refusal, a build with no
/// dukascopy row the default, and a process whose price bus has NO sidecar attached (no jar, no account armed, or
/// one that is restarting) states no account currency, so a USD pair is admitted as before, an instrument the table
/// refuses by name keeps its words, a pair quoted in another currency is "not now" (the ledger is not known YET:
/// never remembered as a verdict), and the lane's `account_currency` is `None` (the engine keeps its label). The
/// converting answers themselves, over a scripted sidecar, are the bridge's (`crates/bridges/dukascopy/src/ledger_tests.rs`).
#[test]
fn dukascopy_symbol_facts_quoted_falls_back_to_the_unconverting_answer_without_a_stated_currency() {
    dukascopy_list_stated();
    let lane = facts_lane(&DUKASCOPY_REG);
    let demo = account_key("dukascopy");
    for symbol in ["EURUSD", "AAPLUSUSD", "GBPNOK"] {
        assert_eq!(
            lane.symbol_facts_quoted(demo, AccountTier::Demo, symbol),
            lane.symbol_facts(demo, AccountTier::Demo, symbol),
            "{symbol}"
        );
    }
    // a metal or a CFD reads the venue's terms off the sidecar: with none attached it is "not now", never a verdict
    for symbol in ["XAUUSD", "AAPL.CFD"] {
        let why = lane.symbol_facts_quoted(demo, AccountTier::Demo, symbol).expect_err(symbol);
        assert!(why.reason.contains("sidecar is not up"), "{symbol}: {why}");
        assert_eq!(why.code, SymbolPropertiesRefusalCode::RateUnavailable, "{why}");
    }
    for symbol in ["USDJPY", "EURGBP"] {
        let why = lane.symbol_facts_quoted(demo, AccountTier::Demo, symbol).expect_err(symbol);
        assert!(why.reason.contains("sidecar is not up"), "{symbol}: {why}");
        assert_eq!(why.code, SymbolPropertiesRefusalCode::RateUnavailable, "{why}");
        // the unconverting lane keeps its own fence for a node that does not convert
        let fence = lane.symbol_facts(demo, AccountTier::Demo, symbol).expect_err("fence");
        assert_eq!(fence.code, SymbolPropertiesRefusalCode::Verdict, "{fence}");
        assert!(fence.reason.contains("quoted in"), "{fence}");
    }
    assert!(lane.symbol_facts_quoted(demo, AccountTier::Demo, "GBPUSD").is_ok());
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why =
            lane.symbol_facts_quoted(account_key("dukascopy"), tier, "USDJPY").expect_err("tier");
        assert!(why.reason.contains("`demo` account only"), "{tier:?}: {why}");
        assert_eq!(
            lane.account_currency(account_key("dukascopy"), tier, &start()),
            None,
            "{tier:?}"
        );
    }
    assert_eq!(
        lane.account_currency(demo, AccountTier::Demo, &start()),
        None,
        "no sidecar attached: no currency, never USD"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts_quoted(account_key("dukascopy"), AccountTier::Demo, "EURUSD")
        .expect_err("no dukascopy row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
}

/// **A dukascopy start that is REFUSED mounts nothing**: the planted adapter holds no credentials, so its start is
/// declined, and the lane's mount stays the symbol the account's row STATES (`EURUSD`; owner, 2026-11-13: no
/// compiled symbol) whatever symbol the declined start named. An account whose row states none has no mount.
#[test]
fn a_refused_dukascopy_start_leaves_the_mount_the_accounts_own() {
    let demo = account_key("dukascopy");
    let policy =
        vike_tradehub_core::AdapterPolicy::default().with_account_row(vike_secrets::AccountRow {
            symbol: Some("EURUSD".to_string()),
            ..vike_secrets::account_row(1, "dukascopy", AccountTier::Demo, None, true)
        });
    let lane = lane(&DUKASCOPY_REG, &policy);
    assert_eq!(lane.dukascopy_mount(demo), "EURUSD", "before any start");
    let on = |symbol: &str| AdapterStart { symbol: symbol.to_string(), ..start() };
    let refused = lane
        .start_adapter(demo, AccountTier::Demo, &on("USDJPY"), events(), None)
        .expect_err("no credentials");
    assert!(!refused.refusal_text.is_empty());
    assert_eq!(lane.dukascopy_mount(demo), "EURUSD", "a declined start remembers nothing");
    assert_eq!(
        facts_lane(&DUKASCOPY_REG).dukascopy_mount(demo),
        "",
        "no row states a symbol: no mount, never a compiled one"
    );
}

/// A dukascopy row that comes up LIVE and declares the one-sidecar resource under a name of its own (the claim set
/// is process-global), so the lane's remembered mount can be read after a start that came up and after starts that
/// were declined, the way the real bridge declines a second account.
struct Mounts;

impl VenueAdapter for Mounts {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::Dukascopy
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        super::testutil::exclusive_declaration("the dukascopy-mount test's resource")
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        AdapterOutcome {
            exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                client: Box::new(vike_tradehub_core::test_support::doubles::NoopClient),
                bound_tier: AccountTier::Demo,
                grid: None,
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
            }),
            reconcile: None,
            identity: None,
        }
    }
}

static MOUNTS: Mounts = Mounts;
static MOUNTS_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&MOUNTS)];

/// **The money the dukascopy ledger books at par is the symbol of the engine that holds the sidecar**, not a
/// DECLINED start's: the asking account's own row's (`EURUSD` for the default account, `EURGBP` for the labelled one)
/// until a start came up, then the last start that came up, whatever order the accounts were started in
/// (the default account first, then the labelled holder, and the other way round), unmoved by another venue's
/// start and kept by the next generation of the lane. A declined second start (the default account that yields,
/// the holder asked again while it runs) must not change how the RUNNING holder's facts are judged.
#[test]
fn the_dukascopy_mount_is_the_symbol_of_the_start_that_came_up_and_no_declined_start_moves_it() {
    let policy = vike_tradehub_core::AdapterPolicy::default()
        .with_account_row(vike_secrets::AccountRow {
            symbol: Some("EURUSD".to_string()),
            ..vike_secrets::account_row(1, "dukascopy", AccountTier::Demo, None, true)
        })
        .with_account_row(vike_secrets::AccountRow {
            symbol: Some("EURGBP".to_string()),
            ..vike_secrets::account_row(2, "dukascopy", AccountTier::Demo, Some("ALT"), true)
        });
    let lane = lane(&MOUNTS_REG, &policy);
    let on = |symbol: &str| AdapterStart { symbol: symbol.to_string(), ..start() };
    let default_account = account_key("dukascopy");
    let labelled = account_key("dukascopy#ALT");
    assert_eq!(lane.dukascopy_mount(default_account), "EURUSD", "before any start");
    assert_eq!(
        lane.dukascopy_mount(labelled),
        "EURGBP",
        "each account's own row, before any start"
    );

    // the boot order: the default account first (it yields to the labelled row), the labelled holder last
    let yielded = lane
        .start_adapter(default_account, AccountTier::Demo, &on("USDJPY"), events(), None)
        .expect_err("the default account yields the sidecar to the active labelled row");
    assert!(!yielded.refusal_text.is_empty());
    assert_eq!(
        lane.dukascopy_mount(default_account),
        "EURUSD",
        "the account that yielded mounted nothing"
    );
    let holder = lane
        .start_adapter(labelled, AccountTier::Demo, &on("EURGBP"), events(), None)
        .unwrap_or_else(|refused| panic!("the holder starts: {}", refused.refusal_text));
    assert_eq!(lane.dukascopy_mount(default_account), "EURGBP", "the holder's mount");

    // while the holder runs, every other start is declined and moves nothing
    assert!(
        lane.start_adapter(default_account, AccountTier::Demo, &on("GBPJPY"), events(), None)
            .is_err()
    );
    let again = lane
        .start_adapter(labelled, AccountTier::Demo, &on("USDJPY"), events(), None)
        .expect_err("the process's one sidecar is claimed: a second start is refused");
    assert!(!again.refusal_text.is_empty());
    assert_eq!(
        lane.dukascopy_mount(default_account),
        "EURGBP",
        "a declined second start leaves the holder's mount"
    );
    let _ = lane.start_adapter(
        account_key("binance"),
        AccountTier::Demo,
        &on("BTCUSDT"),
        events(),
        None,
    );
    assert_eq!(
        lane.dukascopy_mount(default_account),
        "EURGBP",
        "another venue's start moves nothing"
    );
    let next = lane.successor(HashMap::new(), super::testutil::snapshot_of(&policy));
    assert_eq!(
        next.dukascopy_mount(default_account),
        "EURGBP",
        "a refreshed generation of the lane keeps it"
    );

    // the holder ends and its account starts again on another pair: that start came up, so it is the mount
    drop(holder);
    let _restarted = lane
        .start_adapter(labelled, AccountTier::Demo, &on("AUDUSD"), events(), None)
        .unwrap_or_else(|refused| panic!("the restart runs: {}", refused.refusal_text));
    assert_eq!(
        lane.dukascopy_mount(default_account),
        "AUDUSD",
        "a start that came up moves the mount"
    );
}
