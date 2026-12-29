//! The symbol facts read from a listing with the account's own credentials or network: alpaca, hyperliquid, okx, ctrader and oanda, and oanda's account currency.

use super::*;

static ALPACA: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Alpaca,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
static ALPACA_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&ALPACA)];

/// **alpaca's facts are the account's own listing, never the public one**: a `live` account is refused
/// (the adapter trades its sandbox only), an account with no credentials lists nothing and says so (no
/// request leaves), and a build with no alpaca row answers the default.
#[test]
fn alpaca_symbol_facts_come_from_the_accounts_own_listing() {
    let lane = facts_lane(&ALPACA_REG);
    let live =
        lane.symbol_facts(account_key("alpaca"), AccountTier::Live, "AAPL").expect_err("live");
    assert_eq!(live.code, SymbolPropertiesRefusalCode::Verdict, "{live}");
    assert!(live.reason.contains("sandbox only"), "{live}");
    let none =
        lane.symbol_facts(account_key("alpaca"), AccountTier::Demo, "AAPL").expect_err("no key");
    assert_eq!(
        none.reason,
        format!(
            "alpaca: {PROPERTIES_LIST_UNAVAILABLE}: alpaca: this account holds no complete sandbox \
             credentials (CLIENT_ID, CLIENT_SECRET and ACCOUNT_ID)"
        ),
        "no credentials: refused by field name, asked of nothing"
    );
    assert_eq!(
        none.code,
        SymbolPropertiesRefusalCode::ListUnavailable,
        "a missing credential is not a verdict on the symbol: {none}"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts(account_key("alpaca"), AccountTier::Demo, "AAPL")
        .expect_err("no alpaca row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
    // Another venue still reads the public list (the trap above answers for it).
    let other =
        lane.symbol_facts(account_key("bybit"), AccountTier::Demo, "ETHUSDT").expect_err("trap");
    assert!(other.reason.contains("public list must not be asked for"), "{other}");
}

/// **hyperliquid's facts are the ASKING account's network's universe**: a `demo` account (testnet) is asked for the
/// testnet listing and a `live` one for mainnet's, through the same lane, so a coin only mainnet lists is refused
/// at the door for the testnet account (no extra-symbol slot spent) and the same coin is sized on each network's
/// own grid. Every other venue still reads the one public list.
#[test]
fn hyperliquid_symbol_facts_follow_the_accounts_network() {
    use super::symbol_facts::SymbolPropertiesCache;
    // Asked by USER name (decision 0290): the kept rows say which listing row a name is.
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    use vike_hyperliquid::symbol_properties::HYPERLIQUID_TESTNET_LIST;
    use vike_model::{Contract, ContractPerp, Instrument, Margining, SymbolProperties};
    let perp = |coin: &str, tick: f64| {
        Instrument::new(
            vike_model::Venue::Hyperliquid,
            coin,
            coin,
            "USDC",
            Contract::Perp(ContractPerp {
                margining: Margining::Linear,
                settle: vike_model::Asset::USDC,
                value_currency: None,
                funding_interval_ms: Some(3_600_000),
                settling_ms: None,
            }),
        )
        .with_properties(SymbolProperties {
            tick_size: tick,
            step_size: 0.001,
            min_qty: 0.001,
            min_notional: 10.0,
            ..Default::default()
        })
    };
    let (mainnet, testnet) = (vec![perp("BTC", 0.1), perp("XRP", 0.0001)], vec![perp("BTC", 1.0)]);
    let lane = lane(&ALPACA_REG, &vike_tradehub_core::AdapterPolicy::default()).with_symbol_facts(
        std::sync::Arc::new(SymbolPropertiesCache::new(std::sync::Arc::new(
            move |key| match key {
                "hyperliquid" => Ok(mainnet.clone()),
                k if k == HYPERLIQUID_TESTNET_LIST => Ok(testnet.clone()),
                other => Err(format!("{other}: the public list must not be asked for")),
            },
        ))),
    );

    // The testnet account: XRP is not listed there, BTC is, on the testnet's tick.
    let demo = account_key("hyperliquid");
    let why =
        lane.symbol_facts(demo, AccountTier::Demo, "XRPUSDC.P").expect_err("not on the testnet");
    assert_eq!(why.code, SymbolPropertiesRefusalCode::NoInstrument, "{why}");
    assert!(
        why.reason.contains("no instrument XRPUSDC.P") && why.reason.contains("testnet"),
        "{why}"
    );
    assert_eq!(
        lane.symbol_facts(demo, AccountTier::Demo, "BTCUSDC.P").expect("BTC").properties.tick_size,
        1.0
    );

    // The mainnet account: the mainnet universe, XRP included, BTC on mainnet's tick.
    let live = account_key("hyperliquid");
    assert!(lane.symbol_facts(live, AccountTier::Live, "XRPUSDC.P").is_ok());
    assert_eq!(
        lane.symbol_facts(live, AccountTier::Live, "BTCUSDC.P").expect("BTC").properties.tick_size,
        0.1
    );

    // A quoted ask (a node that converts) takes the same road for a venue with no rate source of its own.
    assert_eq!(
        lane.symbol_facts_quoted(demo, AccountTier::Demo, "BTCUSDC.P")
            .expect("BTC")
            .properties
            .tick_size,
        1.0
    );
}

/// **okx's facts are the ASKING account's network's list too**: demo and mainnet share a host and the demo is a
/// header, and the two lists differ (the USDT dated futures exist on the demo alone). A `demo` account is asked
/// of the simulated-trading list and a `live` one of mainnet's, through the same lane, for a dated future (one
/// symbol at a time) and for a swap (the bulk list), so a demo-only future is admitted for the demo account and
/// refused for the live one.
#[test]
fn okx_symbol_facts_follow_the_accounts_network() {
    use super::symbol_facts::SymbolPropertiesCache;
    use vike_okx::symbol_properties::OKX_DEMO_LIST;
    let row = |instrument: &str, inst_type: &str, expires: bool| {
        serde_json::json!({
            "instType": inst_type, "instId": instrument, "uly": "QTUM-USDT", "instFamily": "QTUM-USDT",
            "baseCcy": "", "quoteCcy": "", "settleCcy": "USDT", "ctVal": "10", "ctMult": "1",
            "ctValCcy": "QTUM", "ctType": "linear", "alias": "",
            "expTime": if expires { (vike_model::now_ms() + 90 * 86_400_000).to_string() } else { String::new() },
            "tickSz": "0.001", "lotSz": "1", "minSz": "1", "maxMktSz": "1000", "state": "live",
        })
    };
    let rows = |list: &[(&str, &str, bool)]| {
        vike_okx::catalog::parse_instruments(&serde_json::json!({
            "data": list.iter().map(|(i, t, e)| row(i, t, *e)).collect::<Vec<_>>()
        }))
    };
    let mainnet = rows(&[("QTUM-USDT-SWAP", "SWAP", false), ("OLD-USDT-SWAP", "SWAP", false)]);
    let demo = rows(&[("QTUM-USDT-SWAP", "SWAP", false), ("QTUM-USDT-261106", "FUTURES", true)]);
    let (bulk_main, bulk_demo) = (mainnet.clone(), demo.clone());
    let list: super::symbol_facts::InstrumentList = std::sync::Arc::new(move |key| match key {
        "okx" => Ok(bulk_main.clone()),
        k if k == OKX_DEMO_LIST => Ok(bulk_demo.clone()),
        other => Err(format!("{other}: the public list must not be asked for")),
    });
    let one: super::symbol_facts::SymbolLister = std::sync::Arc::new(move |key, symbol| {
        let from = if key == OKX_DEMO_LIST { &demo } else { &mainnet };
        Ok(from.iter().filter(|r| r.raw_symbol == symbol).cloned().collect())
    });
    let lane = lane(&ALPACA_REG, &vike_tradehub_core::AdapterPolicy::default()).with_symbol_facts(
        std::sync::Arc::new(SymbolPropertiesCache::new(list).with_symbol_lister(one)),
    );

    let demo = account_key("okx");
    assert!(
        lane.symbol_facts(demo, AccountTier::Demo, "QTUM-USDT-261106").is_ok(),
        "the demo-only future"
    );
    assert!(lane.symbol_facts(demo, AccountTier::Demo, "QTUM-USDT-SWAP").is_ok());
    let why =
        lane.symbol_facts(demo, AccountTier::Demo, "OLD-USDT-SWAP").expect_err("mainnet-only swap");
    assert!(
        why.reason.contains("no instrument OLD-USDT-SWAP")
            && why.reason.contains("simulated-trading"),
        "{why}"
    );

    let live = account_key("okx");
    let why =
        lane.symbol_facts(live, AccountTier::Live, "QTUM-USDT-261106").expect_err("not on mainnet");
    assert!(why.reason.contains("no instrument QTUM-USDT-261106"), "{why}");
    assert!(
        lane.symbol_facts(live, AccountTier::Live, "OLD-USDT-SWAP").is_ok(),
        "mainnet's own swap"
    );
}

static CTRADER: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Ctrader,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
static CTRADER_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&CTRADER)];

/// **ctrader's facts are the account's own session listing, never the public one**: a `live` or `paper`
/// account is refused (the adapter dials the demo host alone), an account with no credentials lists
/// nothing and says so (no session opens), and a build with no ctrader row answers the default.
#[test]
fn ctrader_symbol_facts_come_from_the_accounts_own_session() {
    let lane = facts_lane(&CTRADER_REG);
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why = lane.symbol_facts(account_key("ctrader"), tier, "EURUSD").expect_err("not demo");
        assert!(why.reason.contains("demo account only"), "{tier:?}: {why}");
    }
    let none =
        lane.symbol_facts(account_key("ctrader"), AccountTier::Demo, "EURUSD").expect_err("no key");
    assert_eq!(
        none,
        super::symbol_facts::coded(
            SymbolPropertiesRefusalCode::ListUnavailable,
            format!(
                "ctrader: {PROPERTIES_LIST_UNAVAILABLE}: ctrader: this account holds no usable \
                 credentials (the OAuth grant and the application pair)"
            )
        ),
        "no credentials: nothing to authenticate with, the public list is never asked"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts(account_key("ctrader"), AccountTier::Demo, "EURUSD")
        .expect_err("no ctrader row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
}

/// **oanda's facts are the account's own listing too, for a `demo` account only**: a `live` or `paper`
/// account is refused (the adapter trades its practice account alone), an account with no credentials is
/// refused in words before any request is built (an unknown currency is never "any currency"), and a build
/// with no oanda row answers the default. The public list (the trap) is never asked.
#[test]
fn oanda_symbol_facts_come_from_the_accounts_own_listing() {
    let lane = facts_lane(&OANDA_REG);
    for tier in [AccountTier::Live, AccountTier::Paper] {
        let why = lane.symbol_facts(account_key("oanda"), tier, "GBPUSD").expect_err("not demo");
        assert!(why.reason.contains("practice account only"), "{tier:?}: {why}");
    }
    let none =
        lane.symbol_facts(account_key("oanda"), AccountTier::Demo, "GBPUSD").expect_err("no key");
    assert_eq!(none.code, SymbolPropertiesRefusalCode::ListUnavailable, "{none}");
    assert_eq!(
        none.reason,
        format!(
            "oanda: {PROPERTIES_LIST_UNAVAILABLE}: oanda: this account holds no usable credentials \
             (API_KEY and ACCOUNT_ID)"
        ),
        "no credentials: refused before a request, asked of nothing"
    );
    let absent = facts_lane(&SPEAKS_REG)
        .symbol_facts(account_key("oanda"), AccountTier::Demo, "GBPUSD")
        .expect_err("no oanda row");
    assert_eq!(absent, super::symbol_facts::verdict(super::symbol_facts::NOT_ANSWERED));
}

/// **The tier fences of ctrader and oanda, word for word, on both lanes**: an account at a tier the adapter does not
/// trade is refused with the venue's whole sentence, coded as a verdict, whether the node converts or not.
#[test]
fn the_ctrader_and_oanda_tier_fences_keep_their_words() {
    for (registry, venue, symbol, words) in [
        (
            &CTRADER_REG,
            "ctrader",
            "EURUSD",
            "ctrader: this adapter trades its demo account only (a `demo` account), so no instrument is looked \
             up for any other tier",
        ),
        (
            &OANDA_REG,
            "oanda",
            "GBPUSD",
            "oanda: this adapter trades its practice account only (a `demo` account), so no instrument is \
             looked up for any other tier",
        ),
    ] {
        let lane = facts_lane(registry);
        for tier in [AccountTier::Live, AccountTier::Paper] {
            let refused = Err(super::symbol_facts::verdict(words));
            assert_eq!(
                lane.symbol_facts(account_key(venue), tier, symbol),
                refused,
                "{venue} {tier:?}"
            );
            assert_eq!(
                lane.symbol_facts_quoted(account_key(venue), tier, symbol),
                refused,
                "{venue} {tier:?} converting"
            );
        }
    }
}

/// **A listing that could not be read at all is an error, never a fact and never the USD default**, for every
/// account-listed venue (`TradeLaneBridge::account_listed_facts`, `listed_currency`): a venue whose listing fails
/// before it names a currency (ctrader's lenient listing hands its session failure on with `?`) is answered that
/// failure's own words on the plain and the converting lane, though the account holds credentials (where an
/// unnamed currency IS the assumed USD), and its currency read answers the same words.
#[test]
fn a_listing_that_could_not_be_read_is_an_error_never_a_fact_or_the_usd_default() {
    use super::symbol_facts::{PerAccount, SymbolPropertiesCacheAccountListed};
    use vike_bridge_core::symbol_properties::{
        QuoteRateGuard, SymbolPropertiesAccountSource, SymbolPropertiesError,
    };
    use vike_bridge_core::venue_adapter::AdapterInputs;
    use vike_model::{Instrument, QuoteRate};

    const FAILED: &str = "symbols: timed out";
    /// A credentialed account whose session fails: nothing is listed, no currency named, nothing priced.
    struct ListingFails;
    impl SymbolPropertiesAccountSource for ListingFails {
        type Spec = vike_oanda::SymbolPropertiesAccountSpecOanda;
        fn tier_refusal(_: AccountTier) -> Option<&'static str> {
            None
        }
        fn from_inputs(_: &AdapterInputs<'_>) -> Result<Self, String> {
            Ok(Self)
        }
        fn account_fingerprint(&self) -> Option<u64> {
            Some(1)
        }
        fn listing(
            &self,
            _: &dyn Fn(Result<String, String>) -> Result<String, String>,
        ) -> Result<(String, Vec<Instrument>), String> {
            Err(FAILED.to_string())
        }
        fn currency(&self) -> Result<String, String> {
            Err(FAILED.to_string())
        }
        fn rate(
            &self,
            _: &str,
            _: &str,
            _: &mut QuoteRateGuard<'_>,
        ) -> Result<Option<QuoteRate>, SymbolPropertiesError> {
            unreachable!("nothing was listed, so nothing is priced")
        }
    }

    let (lane, oanda) = (facts_lane(&OANDA_REG), account_key("oanda"));
    for convert in [false, true] {
        let kept = PerAccount::<SymbolPropertiesCacheAccountListed<_>>::default();
        let why = lane
            .account_listed_facts::<ListingFails>(
                &kept,
                |_, _| None,
                oanda,
                AccountTier::Demo,
                "EURUSD",
                convert,
            )
            .expect_err("nothing was listed");
        assert_eq!(why.code, SymbolPropertiesRefusalCode::ListUnavailable, "convert {convert}");
        assert_eq!(
            why.reason,
            format!("oanda: {PROPERTIES_LIST_UNAVAILABLE}: {FAILED}"),
            "convert {convert}"
        );
    }
    assert_eq!(
        lane.listed_currency::<ListingFails>(oanda, AccountTier::Demo),
        Err(FAILED.to_string())
    );
}

/// A lane holding ONE oanda demo account (row 1, `active` as given) with its practice keys, on the address `base`.
fn oanda_lane(base: &str, active: bool) -> TradeLaneBridge {
    use vike_secrets::{AccountRow, AccountRows};
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VenueUrls};

    let urls = VenueUrls::from_rows(
        "oanda",
        [UrlProtocol::Rest, UrlProtocol::Stream]
            .map(|p| ("oanda", UrlType::Demo, UrlChannel::Trade, p, "", base)),
    );
    let settings = BTreeMap::from([(
        "oanda".to_string(),
        vike_secrets::venue_setting::VenueSettings::default().with_urls(urls),
    )]);
    let mut keys = vike_secrets::account_credentials::CredentialRegistry::new();
    keys.insert_account(1, "API_KEY", "tok-list");
    keys.insert_account(1, "ACCOUNT_ID", "101-004-1234567-001");
    let row = AccountRow {
        id: 1,
        venue: "oanda".to_string(),
        tier: AccountTier::Demo,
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
    let accounts = vike_secrets::account_directory::AccountDirectory::from_rows(
        AccountRows::Known(vec![row]),
        None,
    )
    .with_credentials(keys);
    TradeLaneBridge::new(&OANDA_REG, HashMap::new(), &accounts, &settings)
}

/// **A kept session is used only while its account still runs at its tier** (`TradeLaneBridge::still_runs`, read
/// from the rows on each call): a running demo account passes; the same account inactive, or asked for at another
/// tier, is refused in words.
#[test]
fn a_kept_session_is_used_only_while_its_account_runs() {
    let demo = account_key("oanda");
    assert_eq!(
        (oanda_lane("http://127.0.0.1:9", true).still_runs(demo, AccountTier::Demo))(),
        Ok(())
    );
    let stopped = (oanda_lane("http://127.0.0.1:9", false).still_runs(demo, AccountTier::Demo))()
        .expect_err("inactive");
    assert!(stopped.contains("does not run") && stopped.contains("refresh again"), "{stopped}");
    let other = (oanda_lane("http://127.0.0.1:9", true)
        .still_runs(account_key("oanda"), AccountTier::Live))();
    assert!(other.is_err(), "another tier: {other:?}");
}

/// **An oanda account's start reads its list ONCE, and each refresh reads it anew** (`TradeLaneBridge::hold_list_reader`,
/// SYM-LISTS 2026-11-16): one `GET /v3/accounts/{id}/instruments` with the account's own practice keys per read. The
/// start's read is refused (OANDA's 401 around a start): the refusal is recorded in its words, nothing is held and
/// NOTHING asks again by itself (no timer). The refresh (the catalog entry's list) reads through the kept reader and
/// holds the rows. Before, only an order's symbol facts filled the slot, so a running account that had not traded left
/// `oanda.json` unwritten. A `live` account and an account with no keys keep no reader.
#[test]
fn an_oanda_start_reads_its_list_once_and_a_refresh_reads_it_again() {
    use std::io::{Read, Write};
    use vike_catalog::CatalogProvider;

    let demo = account_key("oanda");
    assert!(
        facts_lane(&OANDA_REG)
            .hold_list_reader::<vike_oanda::CatalogProviderOanda>(demo, AccountTier::Demo)
            .is_none(),
        "no keys: nothing"
    );

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("assigned port"));
    let list = r#"{"instruments":[{"name":"EUR_USD","type":"CURRENCY","displayName":"EUR/USD","pipLocation":-4,"displayPrecision":5,"tradeUnitsPrecision":0,"minimumTradeSize":"1","maximumOrderUnits":"100000000","marginRate":"0.03"}]}"#;
    let venue = std::thread::spawn(move || {
        let mut heads = Vec::new();
        for (status, body) in
            [(401, r#"{"errorMessage":"Insufficient authorization"}"#), (200, list)]
        {
            let (mut sock, _) = listener.accept().expect("the list is asked");
            let mut head = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut chunk).expect("read the request");
                if n == 0 {
                    break;
                }
                head.extend_from_slice(&chunk[..n]);
            }
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).expect("answer");
            heads.push(String::from_utf8_lossy(&head).into_owned());
        }
        heads
    });
    let lane = oanda_lane(&base, true);

    let live = account_key("oanda");
    assert!(
        lane.hold_list_reader::<vike_oanda::CatalogProviderOanda>(live, AccountTier::Live)
            .is_none(),
        "live: no reader"
    );
    lane.hold_list_reader::<vike_oanda::CatalogProviderOanda>(demo, AccountTier::Demo)
        .expect("a demo account with keys reads")
        .join()
        .expect("read");
    // the bridge's refusal keeps its id through the kept reader, its words whole
    let refused = vike_catalog::held_list::refusals()
        .into_iter()
        .find(|row| row.venue == "oanda")
        .expect("the start's refusal is recorded");
    assert_eq!(
        (refused.why.as_str(), refused.refusal_id),
        (
            "oanda /v3/instruments: OANDA error 401: Insufficient authorization",
            Some(vike_oanda::refusals::RefusalOandaCatalogId::InstrumentsUnread.number()),
        ),
    );

    // The operator's refresh: the gatewayhub's catalog entry lists through the kept reader, a NEW read.
    let entry = vike_catalog::held_list::CatalogProviderHeldList { venue: "oanda", classes: &[] };
    assert_eq!(entry.no_session(), None, "a kept reader is a session");
    let rows = entry.list_instruments().expect("the refresh reads it again");
    assert!(
        rows.iter().any(|r| r.raw_symbol == "EUR_USD" && r.venue == vike_model::Venue::Oanda),
        "{rows:?}"
    );
    assert_eq!(vike_catalog::held_list::refused("oanda"), None, "a read that succeeded forgets it");
    assert!(vike_catalog::held_list::held("oanda").is_some_and(|held| held == rows));

    let asked = venue.join().expect("the venue answered");
    assert_eq!(asked.len(), 2, "the start's read and the refresh's, nothing in between");
    for head in &asked {
        assert!(head.starts_with("GET /v3/accounts/101-004-1234567-001/instruments "), "{head}");
    }
}

/// The kept oanda listing of the default account, primed from no network: a USD account listing `EUR_USD` and
/// `EUR_GBP` (docs-shaped rows, parsed by the bridge's own parser, like `symbol_facts_oanda_grid_tests.rs`).
/// The lane's credential-less catalog has no fingerprint, so `of("", None)` is the entry its asks land on.
fn prime_oanda_listing(lane: &TradeLaneBridge) {
    // A USER name is looked up as its kept row's wire name (decision 0290): the bridge's test kept list.
    vike_oanda::test_support::kept_list_for_tests();
    let row = |name: &str| {
        serde_json::json!({
            "name": name, "type": "CURRENCY", "displayName": name.replace('_', "/"),
            "pipLocation": -4, "displayPrecision": 5, "tradeUnitsPrecision": 0,
            "minimumTradeSize": "1", "maximumOrderUnits": "100000000", "marginRate": "0.03",
        })
    };
    let rows = vike_oanda::parse_instruments(
        &serde_json::json!({ "instruments": [row("EUR_USD"), row("EUR_GBP")] }),
    );
    let lister: super::symbol_facts::CurrencyLister =
        std::sync::Arc::new(move || Ok(("USD".to_string(), rows.clone())));
    lane.oanda_facts_for_test()
        .of("", None)
        .facts("EURUSD", lister)
        .expect("a USD pair on a USD account is admitted");
}

/// **oanda converts a quote currency in `symbol_facts_quoted`, and a venue with no rate source is answered by the
/// plain lane** (decision 0183): over one kept listing (no request made), the plain answer REFUSES a
/// GBP-quoted pair for a USD account with the currency fence's words, while the quoted answer goes on to ask
/// for the rate - which this credential-less account cannot have, so it is refused as a failure of the RATE
/// (transient, never par). A pair in the account's own currency is answered identically by both. A venue with
/// no rate source (bybit) reaches the public list (the trap) exactly as through `symbol_facts`. A broken oanda
/// arm turns one of these red: routed to the plain lane the GBP pair is refused for its currency, routed wider
/// the trap is never reached.
#[test]
fn symbol_facts_quoted_routes_oanda_to_the_converting_source_and_bybit_to_the_plain_one() {
    let lane = facts_lane(&OANDA_REG);
    prime_oanda_listing(&lane);
    let oanda = account_key("oanda");

    let plain = lane
        .symbol_facts(oanda, AccountTier::Demo, "EURGBP")
        .expect_err("a GBP quote on a USD account");
    assert_eq!(plain.code, SymbolPropertiesRefusalCode::Verdict, "{plain}");
    assert!(
        plain.reason.contains("quoted in GBP")
            && plain.reason.contains("account's currency is USD"),
        "the plain lane keeps the currency fence: {plain}"
    );
    let quoted = lane
        .symbol_facts_quoted(oanda, AccountTier::Demo, "EURGBP")
        .expect_err("no credentials, no rate");
    assert_eq!(quoted.code, SymbolPropertiesRefusalCode::RateUnavailable, "{quoted}");
    assert_eq!(
        quoted.reason,
        format!(
            "oanda: {PROPERTIES_RATE_UNAVAILABLE}: no rate for GBP in USD (oanda home conversion \
             unavailable: oanda: this account holds no usable credentials (API_KEY and ACCOUNT_ID))"
        ),
        "the converting lane asked for the rate"
    );

    let own = lane
        .symbol_facts_quoted(oanda, AccountTier::Demo, "EURUSD")
        .expect("a USD pair needs no rate");
    assert_eq!(
        own.quote_currency, None,
        "quoted in the account's own currency: no currency, no rate"
    );
    // ...and the converting lane STATES the ledger its answer is in (review 2), which the plain one never did
    assert_eq!(own.account_currency, Some(vike_model::Asset::USD));
    assert_eq!(
        Ok(SymbolPropertiesWire { account_currency: None, ..own }),
        lane.symbol_facts(oanda, AccountTier::Demo, "EURUSD"),
        "both lanes answer it alike"
    );

    let other = lane
        .symbol_facts_quoted(account_key("bybit"), AccountTier::Demo, "ETHUSDT")
        .expect_err("trap");
    assert!(other.reason.contains("public list must not be asked for"), "{other}");
}

/// **oanda's lane reads an account currency, and a read that fails is said, never guessed**: a `demo` oanda
/// account with no credentials has none and the lane logs why (the ledger then keeps its label); a `live` one is
/// refused the same way; a venue with no currency source (bybit, binance) reads nothing and says nothing. A
/// deleted or widened oanda arm turns this red. (The happy path, the summary's currency, needs a scripted
/// catalog the lane has no seam for; `vike_oanda`'s `catalog_tests` read the summary over HTTP.)
#[test]
fn oanda_reads_an_account_currency_and_a_failed_read_is_said() {
    let lane = facts_lane(&OANDA_REG);
    let read = |venue: &str, tier| {
        let (got, events) = vike_log::capture::captured(|| {
            lane.account_currency(account_key(venue), tier, &start())
        });
        let said: Vec<String> = events
            .into_iter()
            .filter(|e| e.level == tracing::Level::WARN)
            .map(|e| e.message)
            .filter(|m| m.contains("the account's currency could not be read"))
            .collect();
        (got, said)
    };
    let (got, said) = read("oanda", AccountTier::Demo);
    assert_eq!(got, None, "no credentials: no currency, never a default");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("oanda:") && said[0].contains("no usable credentials"), "{said:?}");
    let (got, said) = read("oanda", AccountTier::Live);
    assert_eq!(got, None);
    assert!(said.len() == 1 && said[0].contains("practice account only"), "{said:?}");
    for venue in ["bybit", "binance"] {
        let (got, said) = read(venue, AccountTier::Demo);
        assert_eq!((got, said.len()), (None, 0), "{venue} reads no currency here: {said:?}");
    }
}

/// The lane's reply about the account's currency for `venue`'s `account` (a label of its own, so the process-wide
/// "said once" memory of one test never hides another's line), as the wire writes it, with the warn lines it logged.
fn told_for(
    lane: &TradeLaneBridge,
    venue: &str,
    tier: AccountTier,
    account: &str,
    ask: &AdapterStart,
) -> ((Option<vike_model::Asset>, bool), Vec<String>) {
    let target = account_key(&format!("{venue}#{account}"));
    let (told, events) =
        vike_log::capture::captured(|| lane.account_currency_stated(target, tier, ask));
    let warns =
        events.into_iter().filter(|e| e.level == tracing::Level::WARN).map(|e| e.message).collect();
    (account_currency_wire(told.as_ref()), warns)
}

/// **A converting venue whose read of the account's currency came back empty is told to the node as USD,
/// ASSUMED** (owner ruling 2026-10-19, repeated: "the account currency is what the venue API states; if the API
/// does not state it, or the read fails: USD"): the same flag FXCM's lane sets, said once at `warn` in FXCM's words.
/// A demo oanda or ctrader account with no credentials stands for "the read failed" (it can read nothing).
/// Nothing is assumed where the node cannot convert (a `live` or `paper` tier), for a venue with no currency source
/// (bybit), for ig while the node did not ask the budgeted read, or for dukascopy while no sidecar is attached
/// (the ledger is not known YET: its facts say "not now").
#[test]
fn a_converting_demo_account_whose_currency_read_was_empty_is_told_as_assumed_usd() {
    for (registry, venue) in [(&OANDA_REG, "oanda"), (&CTRADER_REG, "ctrader")] {
        let lane = facts_lane(registry);
        let (told, warns) =
            told_for(&lane, venue, AccountTier::Demo, "ASSUMEDUSD", &start_reading_currency());
        assert_eq!(told, (Some(vike_model::Asset::USD), true), "{venue}");
        let words = format!("{venue} account currency not reported by the venue: assuming USD");
        assert_eq!(warns.iter().filter(|w| w.contains(&words)).count(), 1, "{venue}: {warns:?}");
        assert!(warns.iter().any(|w| w.contains("no usable credentials")), "the reason: {warns:?}");
        // again: still assumed, and said no second time
        let (again, warns) =
            told_for(&lane, venue, AccountTier::Demo, "ASSUMEDUSD", &start_reading_currency());
        assert_eq!(again, (Some(vike_model::Asset::USD), true), "{venue}");
        assert!(warns.iter().all(|w| !w.contains(&words)), "{venue}: said once: {warns:?}");
        // a tier that never converts is told nothing it could act on
        for tier in [AccountTier::Live, AccountTier::Paper] {
            let (told, _) = told_for(&lane, venue, tier, "ASSUMEDTIER", &start());
            assert_eq!(told, (None, false), "{venue} {tier:?}");
        }
    }
    let (told, warns) = told_for(
        &facts_lane(&OANDA_REG),
        "bybit",
        AccountTier::Demo,
        "ASSUMEDBYBIT",
        &start_reading_currency(),
    );
    assert_eq!((told, warns.len()), ((None, false), 0), "no currency source: {warns:?}");
    // ig: a login and a read out of IG's allowance are spent only for a start that asks (`read_account_currency`)
    let ig = facts_lane(&IG_REG);
    let (told, warns) = told_for(&ig, "ig", AccountTier::Demo, "ASSUMEDIG", &start());
    assert_eq!((told, warns.len()), ((None, false), 0), "not asked: {warns:?}");
    let (told, _) = told_for(&ig, "ig", AccountTier::Demo, "ASSUMEDIG", &start_reading_currency());
    assert_eq!(told, (Some(vike_model::Asset::USD), true), "asked, and the read came back empty");
    // dukascopy: no sidecar attached is "not now", never USD
    let (told, warns) = told_for(
        &facts_lane(&DUKASCOPY_REG),
        "dukascopy",
        AccountTier::Demo,
        "ASSUMEDDUK",
        &start(),
    );
    assert_eq!((told, warns.len()), ((None, false), 0), "no sidecar attached: {warns:?}");
}
