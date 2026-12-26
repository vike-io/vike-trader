use std::sync::{Mutex, PoisonError};

use vike_data::{DataClientError, DataClientSubscriptionId};
use vike_hub_protocol::auth::Scope;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::test_support::bar_interval;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote, TickTrade};
use vike_model::{AccountTier, SeriesKey};

use super::*;
use vike_model::InstrumentKey;

/// `build_client`'s own source text, from its signature to its closing brace — what the structural
/// pins below read, because a constructor that is built and dropped shows nothing of how it was
/// configured (the feeds keep their switches in private fields, and the only way to see them work is
/// to subscribe, which dials the venue).
fn build_client_source() -> &'static str {
    let src = include_str!("venues.rs");
    let body = &src[src.find("pub fn build_client(").expect("build_client")..];
    &body[..body.find("\n}\n").expect("build_client's closing brace")]
}

/// The arm of `venue`: from its `"<venue>" =>` line to the line at the arms' own indent that opens
/// the next arm, the comment above it, or the fallback.
fn arm_of(body: &'static str, venue: &str) -> &'static str {
    let start = body
        .find(&format!("\n        \"{venue}\" =>"))
        .unwrap_or_else(|| panic!("no `{venue}` arm in build_client"))
        + 1;
    let rest = &body[start..];
    let end = ["\n        \"", "\n        //", "\n        other =>"]
        .into_iter()
        .filter_map(|marker| rest[1..].find(marker).map(|at| at + 1))
        .min()
        .unwrap_or(rest.len());
    &rest[..end]
}

fn holder() -> DataLaneHolder {
    DataLaneHolder { session: 7, peer: None, scope: Scope::Read, key_id: None }
}

/// A sink that discards everything: these tests look at what is built, not at what it emits.
struct Silent;

impl DataClientSink for Silent {
    fn seed_bars(&self, _k: SeriesKey, _b: Vec<Bar>) {}
    fn close_bar(&self, _k: SeriesKey, _b: Bar) {}
    fn forming_bar(&self, _k: SeriesKey, _b: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _p: f64, _t: i64) {}
    fn quote(&self, _: InstrumentKey, _q: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _t: TickTrade) {}
    fn book(&self, _: InstrumentKey, _b: Arc<L2Book>) {}
}

/// Engines over no rows: every engine refuses, naming the row.
fn none() -> MarketDataEngines {
    MarketDataEngines::new(BTreeMap::new())
}

/// [`MarketDataEngines`]'s own source text: the engines' constructors.
fn engines_source() -> &'static str {
    let src = include_str!("venues.rs");
    let body = &src[src.find("impl MarketDataEngines {").expect("the engines")..];
    &body[..body.find("\n}\n").expect("the impl's closing brace")]
}

/// A venue client that does nothing: what a scripted table hands the lane.
struct Mute;

impl DataClient for Mute {
    fn subscribe_bars(
        &mut self,
        _: Symbol,
        _: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Subscribe("mute".into()))
    }
    fn subscribe_quotes(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Subscribe("mute".into()))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Subscribe("mute".into()))
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Subscribe("mute".into()))
    }
    fn unsubscribe(&mut self, _: DataClientSubscriptionId) {}
    fn shutdown(&mut self) {}
}

/// The arms and the stream roster are the same list, in the same order: a venue the lane advertises
/// has an arm, and an arm exists for no venue the lane does not advertise.
/// `crates/vike-gatewayhub/src/registry/registry_tests.rs`'s `a_registry_venue_has_every_site_it_needs`
/// holds the rosters against the client's, both ways; this is the half that needs the arms.
#[test]
fn the_arms_are_exactly_the_stream_roster_in_order() {
    let arms: Vec<&str> = build_client_source()
        .lines()
        .filter_map(|line| {
            let (venue, rest) = line.strip_prefix("        \"")?.split_once('"')?;
            rest.starts_with(" =>").then_some(venue)
        })
        .collect();
    assert_eq!(
        arms,
        roster(RosterLane::Stream),
        "build_client's arms and the Stream roster disagree"
    );
}

/// The both-ways check between the stream roster and [`build_client`]'s behaviour: every rostered
/// venue BUILDS, and every other roster venue is refused naming the table — never with a feature to
/// rebuild with. It is what keeps the constructors themselves compiled AND called in the `data` build.
/// (The datahub's `every_client_venue_builds_or_names_its_feature` adapted: with every bridge linked
/// there is no compiled-out venue to name a feature for.)
#[test]
fn every_stream_venue_builds_a_client_and_no_other_venue_does() {
    // A fresh box's map: every venue's address rows are the release's seed.
    let seeded = vike_secrets::venue_setting::seeded_venue_settings();
    for venue in roster(RosterLane::Stream) {
        let engines = MarketDataEngines::new(seeded.clone());
        if let Err(e) = build_client(venue, Arc::new(Silent), &seeded, &engines) {
            panic!("the stream venue `{venue}` has no client: {e}");
        }
    }
    // With no address rows a CEX feed is refused, naming the row, never built on a guessed host.
    for venue in ["binance", "bybit", "okx", "aster"] {
        let Err(e) = build_client(venue, Arc::new(Silent), &BTreeMap::new(), &none()) else {
            panic!("`{venue}` built a feed with no address row");
        };
        assert!(e.contains("NOT RUNNING") && e.contains("no address row"), "{e}");
    }
    for &venue in vike_model::VENUES {
        if roster(RosterLane::Stream).contains(&venue) {
            continue;
        }
        let Err(e) = build_client(venue, Arc::new(Silent), &BTreeMap::new(), &none()) else {
            panic!("`{venue}` builds a stream client but is not in the Stream roster");
        };
        assert!(e.contains("Table:") && !e.contains("--features"), "{e}");
    }
}

/// **Each CEX arm hands its OWN venue's `mark_streams` row to its OWN feed, and the Polymarket
/// engine sizes its connections from its `ws_tokens_per_socket` row** (decision 0095).
///
/// ⚠ A STRUCTURAL pin, and why it cannot be a behavioural one: [`build_client`] returns a
/// `Box<dyn DataClient>`, the five feeds keep the mark-stream switch in a private field, and
/// the only way to see it work is to subscribe — which dials the venue. What can be held is the
/// wiring in the arms, so this reads the function's own source. It fails for the two defects the
/// wiring can have — an arm that drops the `.with_mark_streams(…)` call (the row would then be
/// stored, shown by `config show` and read by nothing on the data server), and an arm that reads
/// ANOTHER venue's row (a copy-paste of the bybit arm into okx's) — and for a Polymarket engine that
/// stops sizing its connections from the row. `crates/vike-secrets/src/venue_setting_tests.rs`'s
/// `a_venues_mark_stream_row_is_read_under_that_venue_only` is the lookup's behavioural half.
#[test]
fn every_arm_threads_its_own_venues_settings_into_its_own_feed() {
    let body = build_client_source();
    for venue in ["binance", "bybit", "okx", "aster", "hyperliquid"] {
        let text = arm_of(body, venue);
        // A venue holds its streams on the daemon's engine of the venue (decision 0333), hyperliquid on
        // its mainnet engine.
        let built = match venue {
            "binance" | "aster" | "bybit" | "okx" => {
                format!("DataClientBusClient::new(engines.{venue}()?")
            }
            _ => "DataClientBusClient::new(engines.hyperliquid(VenueNetwork::Mainnet)?".to_string(),
        };
        assert!(
            text.contains(&built),
            "the `{venue}` arm must build `{venue}`'s own feed:\n{text}"
        );
        assert!(
            text.contains(&format!(
                ".with_mark_streams(mark_streams_setting(venue_settings, \"{venue}\"))"
            )),
            "the `{venue}` arm must apply `{venue}`'s own mark_streams row:\n{text}"
        );
    }
    let polymarket = arm_of(body, "polymarket");
    assert!(
        polymarket.contains("DataClientBusClient::new(engines.polymarket()?"),
        "the polymarket arm must hold polymarket's own engine:\n{polymarket}"
    );
    let src = include_str!("venues.rs");
    let engine = &src[src.find("pub fn polymarket(&self)").expect("the polymarket engine")..];
    let engine = &engine[..engine.find("\n    }\n").expect("its closing brace")];
    assert!(
        engine.contains("vike_polymarket::feed::tokens_per_socket(")
            && engine.contains(".get(\"polymarket\")"),
        "the polymarket engine must size its connections from polymarket's own settings rows:\n{engine}"
    );
    assert!(
        engine.contains("row.streams_per_connection = [Some(k), Some(k), Some(k), None]"),
        "…and hand the number to the engine's row:\n{engine}"
    );
    // Deribit reads no `venue_setting` row at all, so its arm holds its engine with the sink alone — and must not
    // carry a CEX arm's `mark_streams` wiring (a copy-paste of one).
    let deribit = arm_of(body, "deribit");
    assert!(
        deribit.contains("DataClientBusClient::new(engines.deribit()?"),
        "the `deribit` arm must hold deribit's own engine:\n{deribit}"
    );
    assert!(
        !deribit.contains("mark_streams"),
        "deribit has no mark_streams row — its marks stream chain-wide:\n{deribit}"
    );
}

/// **Owner ruling 7(a) of decision 0164, the one behaviour change of wave 1: the aster feed is
/// built on MAINNET, and no other arm's network moves.**
///
/// A `Demo` data ask reads the testnet hosts, which is what the datahub's aster feed was; the aster engine hands
/// `vike_aster::feed::FEED_TIER` to `AsterBus::new`. The venue half keeps its hosts in a private field,
/// so two halves are held: the engine passes that constant, and the constant resolves,
/// through the bridge's own host table, to the mainnet PUBLIC market-data hosts and not to the
/// testnet ones. ⚠ The tier names a network, never an account: the arm reads no credential, which is
/// why a box whose aster account is `live` can serve this feed without being asked for its key.
#[test]
fn the_aster_arm_requests_mainnet_and_every_other_arm_keeps_its_network() {
    let body = build_client_source();
    let aster = arm_of(body, "aster");
    let engines = engines_source();
    assert!(
        engines.contains("vike_aster::feed::FEED_TIER") && aster.contains("engines.aster()"),
        "the aster arm must hold aster's engine, built with the explicit mainnet tier:\n{aster}\n{engines}"
    );
    assert!(!engines.contains("Demo"), "the aster engine fell back to the Demo tier:\n{engines}");
    assert_eq!(vike_aster::feed::FEED_TIER, AccountTier::Live);
    // The release's rows: the feed tier's `data` hosts are mainnet's, byte for byte.
    let seed = vike_venues::venue_urls::VenueUrls::seed("aster");
    let live = vike_aster::transport::urls::AsterUrls::data(&seed, vike_aster::feed::FEED_TIER)
        .expect("the seed");
    assert_eq!(live.fapi_rest, "https://fapi.asterdex.com");
    assert_eq!(live.sapi_rest, "https://sapi.asterdex.com");
    assert_eq!(live.fapi_websocket, "wss://fstream.asterdex.com");
    assert_eq!(live.sapi_websocket, "wss://sstream.asterdex.com");
    assert_ne!(
        live,
        vike_aster::transport::urls::AsterUrls::exec(&seed, AccountTier::Demo).expect("the seed"),
        "the feed's hosts are the testnet's"
    );
    // The arm names no credential, store or signer: the only thing it reads is the `mark_streams` row.
    let lowered = aster.to_lowercase();
    for word in ["credential", "secret", "sign"] {
        assert!(!lowered.contains(word), "the aster arm reaches for `{word}`:\n{aster}");
    }
    // Every other arm keeps the network its constructor defaults to: no tier is passed at all.
    for venue in roster(RosterLane::Stream) {
        if *venue == "aster" {
            continue;
        }
        let text = arm_of(body, venue);
        assert!(
            text.contains("::new(") && !text.contains("with_env"),
            "the `{venue}` arm must keep its constructor's default network:\n{text}"
        );
        assert!(!text.contains("AccountTier"), "the `{venue}` arm names a tier:\n{text}");
    }
}

/// **The polymarket arm dials its `venue_url` rows**: no settings entry for the venue, or no
/// address row, builds no client — never a stand-in host.
#[test]
fn the_polymarket_arm_without_its_rows_builds_nothing() {
    let no_entry = build_client("polymarket", Arc::new(Silent), &BTreeMap::new(), &none());
    assert!(no_entry.is_err_and(|e| e.contains("polymarket")));
    let no_rows = BTreeMap::from([("polymarket".to_string(), VenueSettings::default())]);
    let Err(e) = build_client("polymarket", Arc::new(Silent), &no_rows, &none()) else {
        panic!("no address row, no client")
    };
    assert!(e.contains("venue_url"), "the refusal names the table: {e}");
}

/// An UNKNOWN venue is refused naming the table — never a feature that does not exist.
#[test]
fn an_unknown_venue_names_the_table_not_a_feature() {
    let err = match build_client("kalshi", Arc::new(Silent), &BTreeMap::new(), &none()) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    };
    assert!(err.contains("kalshi") && err.contains("Table:"), "{err}");
    assert!(!err.contains("--features"), "{err}");
    assert!(
        err.contains(&format!("Table: [{}]", roster(RosterLane::Stream).join(", "))),
        "the refusal must name the stream roster, in order: {err}"
    );
}

/// The lane advertises the stream roster whatever its table holds, and opens through the table it
/// was given: the table's client comes back, and its refusal reaches the caller word for word.
#[test]
fn the_lane_advertises_the_roster_and_opens_through_its_table() {
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let lane = DataLaneBridge::over(Box::new(
        move |venue: &str,
              _sink: Arc<dyn DataClientSink>|
              -> Result<Box<dyn DataClient + Send>, String> {
            seen.lock().unwrap_or_else(PoisonError::into_inner).push(venue.to_string());
            if venue == "okx" {
                return Err("scripted: okx refused".to_string());
            }
            Ok(Box::new(Mute))
        },
    ));
    assert_eq!(lane.venues(), owned(RosterLane::Stream));
    assert!(lane.open(Venue::Binance, &holder(), Arc::new(Silent)).is_ok());
    match lane.open(Venue::Okx, &holder(), Arc::new(Silent)) {
        Ok(_) => panic!("the scripted table refused okx"),
        Err(text) => assert_eq!(text, "scripted: okx refused"),
    }
    assert_eq!(*asked.lock().unwrap_or_else(PoisonError::into_inner), ["binance", "okx"]);
}

/// **One engine per venue for the whole daemon** (decision 0333): every ask of a venue's engine is the same engine, so
/// a pump and every session client of the venue hold their streams on one connection set, with one book per stream;
/// an engine whose rows are missing stays refused, naming the row.
#[test]
fn every_holder_of_a_venue_gets_its_one_engine() {
    let engines = MarketDataEngines::new(vike_secrets::venue_setting::seeded_venue_settings());
    let (a, b) = (engines.binance().expect("built"), engines.binance().expect("built"));
    assert!(Arc::ptr_eq(&a, &b), "one binance engine");
    let (a, b) = (engines.aster().expect("built"), engines.aster().expect("built"));
    assert!(Arc::ptr_eq(&a, &b), "one aster engine");
    let (a, b) = (engines.bybit().expect("built"), engines.bybit().expect("built"));
    assert!(Arc::ptr_eq(&a, &b), "one bybit engine");
    let (a, b) = (engines.okx().expect("built"), engines.okx().expect("built"));
    assert!(Arc::ptr_eq(&a, &b), "one okx engine");
    let (a, b) = (engines.deribit().expect("built"), engines.deribit().expect("built"));
    assert!(Arc::ptr_eq(&a, &b), "one deribit engine");
    // Hyperliquid: one engine per network, each over its network's ONE per-IP budget, which the exec side's
    // user-data sockets count in.
    let main = engines.hyperliquid(VenueNetwork::Mainnet).expect("built");
    let test = engines.hyperliquid(VenueNetwork::Testnet).expect("built");
    assert!(Arc::ptr_eq(&main, &engines.hyperliquid(VenueNetwork::Mainnet).expect("built")));
    assert!(!Arc::ptr_eq(&main, &test), "a network has its own engine");
    use vike_bridge_core::data_client::bus::engine::DataClientBusVenue;
    for (engine, network) in [(&main, VenueNetwork::Mainnet), (&test, VenueNetwork::Testnet)] {
        let budget = engine.venue().ip_budget().expect("the network's budget");
        assert!(Arc::ptr_eq(&budget, &vike_hyperliquid::feed::ip_budget(network)), "{network:?}");
        assert_eq!(*engine.limits(), vike_gatewayhub_client::market_data_limits::HYPERLIQUID);
    }
    assert_eq!(
        *engines.deribit().expect("built").limits(),
        vike_gatewayhub_client::market_data_limits::DERIBIT
    );
    for why in [
        none().binance().err(),
        none().bybit().err(),
        none().okx().err(),
        none().deribit().err(),
        none().hyperliquid(VenueNetwork::Testnet).err(),
    ] {
        let why = why.expect("no rows, no engine");
        assert!(why.contains("NOT RUNNING") && why.contains("no address row"), "{why}");
    }
}

/// **The bybit and okx engines run on the one limits table's rows** (decision 0333), today's numbers: a connection per
/// stream in every class, the book seeded on its own stream (no REST), okx's timed re-seeds batched per connection.
#[test]
fn the_bybit_and_okx_engines_run_on_their_rows() {
    use vike_data::market_data_limits::MarketDataSeed;
    let engines = MarketDataEngines::new(vike_secrets::venue_setting::seeded_venue_settings());
    let bybit = *engines.bybit().expect("built").limits();
    let okx = *engines.okx().expect("built").limits();
    assert_eq!(bybit, vike_gatewayhub_client::market_data_limits::BYBIT);
    assert_eq!(okx, vike_gatewayhub_client::market_data_limits::OKX);
    for row in [bybit, okx] {
        assert_eq!(row.streams_per_connection, [Some(1); 4], "{}", row.venue);
        assert_eq!(row.seed, MarketDataSeed::Resubscribe, "{}", row.venue);
    }
    assert_eq!((okx.args_per_op, okx.reseed_window.as_secs()), (100, 20));
}

/// The production lane serves exactly the stream roster, builds each venue's REAL client without
/// dialling anything, and refuses a venue outside the roster naming it.
#[test]
fn the_production_lane_builds_every_rostered_venue_and_refuses_the_rest() {
    // A fresh box's map (no settings database): every venue's addresses are the release's seed.
    let lane = DataLaneBridge::new(vike_secrets::venue_setting::seeded_venue_settings());
    assert_eq!(lane.venues(), owned(RosterLane::Stream));
    for venue in lane.venues() {
        let typed = Venue::from_word(&venue).expect("a rostered word is a venue");
        assert!(
            lane.open(typed, &holder(), Arc::new(Silent)).is_ok(),
            "the production lane cannot open `{venue}`"
        );
    }
    match lane.open(Venue::Ibkr, &holder(), Arc::new(Silent)) {
        Ok(_) => panic!("a single-session venue has no stream client in this daemon"),
        Err(text) => assert!(text.contains("ibkr") && text.contains("Table:"), "{text}"),
    }
}

/// The production arm refuses an interval deribit's resolution table has no code for: the REAL deribit client
/// (built, never dialled) refuses `4h` in its own `subscribe_bars`.
#[test]
fn the_production_deribit_client_refuses_an_unservable_interval() {
    let rows = vike_secrets::venue_setting::seeded_venue_settings();
    let engines = MarketDataEngines::new(rows.clone());
    let mut client = build_client("deribit", Arc::new(Silent), &rows, &engines).expect("a client");
    let asked = client.subscribe_bars(Symbol::new("BTC-PERPETUAL"), bar_interval("4h"));
    let Err(DataClientError::Subscribe(text)) = asked else {
        panic!("deribit 4h must be refused by the lane")
    };
    assert!(
        text.text().contains("interval \"4h\"") && text.text().contains("Deribit has no 4h"),
        "{text}"
    );
}
