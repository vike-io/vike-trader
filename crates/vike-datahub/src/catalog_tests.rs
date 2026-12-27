use super::*;
use std::assert_matches;

fn lane() -> CatalogLane {
    // A lane whose table is empty: these tests exercise the BUCKET and the MEMO, which are
    // independent of which providers are mounted.
    CatalogLane::new(CatalogTable::new(Vec::new()), CATALOG_TTL)
}

fn instrument(venue: &str, symbol: &str) -> Instrument {
    let venue = vike_model::Venue::from_word(venue).expect("a venue word");
    Instrument::new(venue, symbol, "BTC", "USDT", vike_model::Contract::CryptoSpot)
}

fn fake(venue: &str) -> (String, CatalogFn) {
    let v = venue.to_string();
    (venue.to_string(), Box::new(move || Ok(vec![instrument(&v, "BTCUSDT")])))
}

#[test]
fn a_credentialed_venue_cannot_be_mounted_even_when_a_caller_asks_for_it() {
    // ⚠ THE MUTATION PROOF for 0062's decision 3, and it drives the PRODUCTION constructor
    // rather than a harness: `CatalogTable::new` is what `real_catalog_table` calls. A caller
    // handing it alpaca gets a table that does not serve alpaca — so the refusal cannot be
    // reordered past, because there is no order to get wrong. oanda and ctrader are HELD lists
    // since decision 3's 2026-11-13 amendment (what a running account already read), so they mount.
    let t =
        CatalogTable::new(vec![fake("binance"), fake("alpaca"), fake("oanda"), fake("ctrader")]);
    assert_eq!(t.supported(), vec!["binance", "oanda", "ctrader"]);
    assert!(t.get("alpaca").is_none(), "alpaca must not be reachable through a mounted table");
}

#[test]
fn a_venue_with_no_bulk_list_cannot_be_mounted_either() {
    // ibkr is not credentialed — it has no list at all — and the same constructor rule keeps it
    // out, so the server can never answer `Listed { instruments: [] }` for it by having mounted a
    // provider that returns empty. (ig was its pair until 2026-11-16: its list is a held session's now.)
    let t = CatalogTable::new(vec![fake("ibkr"), fake("okx"), fake("ig")]);
    assert_eq!(t.supported(), vec!["okx", "ig"]);
}

#[test]
fn an_unknown_venue_cannot_be_mounted() {
    let t = CatalogTable::new(vec![fake("kraken"), fake("bybit")]);
    assert_eq!(t.supported(), vec!["bybit"]);
}

#[test]
fn a_fresh_memo_answers_without_spending_a_token() {
    // The server-side leg of "one fetch per TTL, not one per picker open". A client that ignores
    // its own cache and asks a thousand times gets one fetch and 999 free answers, and — the
    // part that matters — does not drain the venue bucket doing it.
    let l = lane();
    let t0 = Instant::now();
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    l.remember("binance", vec![instrument("binance", "BTCUSDT")].into(), t0);
    for _ in 0..1_000 {
        match l.admit("binance", t0) {
            CatalogAdmission::Cached(list) => assert_eq!(list.len(), 1),
            other => panic!("a fresh memo must answer, got {other:?}"),
        }
    }
    // ...and the bucket still holds its remaining burst: a DIFFERENT venue is unaffected and
    // binance itself still has one token left of two.
    assert_eq!(l.admit("okx", t0), CatalogAdmission::Fetch);
    assert_eq!(l.cached_venues(), 1);
}

/// **`held` answers the fresh memo and nothing else** (a `backtester`'s ask, row 9.3): no memo and an expired memo are
/// `None`, a fresh one is the memo's own list, and no answer spends a token or fills the memo. MUTATION PROOF: spend a
/// token in `held` and the burst after the loop is refused.
#[test]
fn held_answers_the_fresh_memo_and_spends_nothing() {
    let l = lane();
    let t0 = Instant::now();
    for _ in 0..10 {
        assert!(l.held("binance", t0).is_none(), "nothing held, nothing fetched");
    }
    assert_eq!(l.cached_venues(), 0, "held fills no memo");
    for _ in 0..CATALOG_VENUE_BURST {
        assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch, "held spent no token");
    }
    let kept: Arc<[Instrument]> = vec![instrument("binance", "BTCUSDT")].into();
    l.remember("binance", Arc::clone(&kept), t0);
    assert!(Arc::ptr_eq(&l.held("binance", t0 + CATALOG_TTL / 2).expect("fresh"), &kept));
    assert!(l.held("binance", t0 + CATALOG_TTL).is_none(), "expired at the TTL");
}

/// **A cached ask hands out the memo's OWN list**, never a copy of it: every ask, and `list`, share the one
/// allocation `remember` stored, and its rows are the ones remembered.
#[test]
fn a_cached_ask_shares_the_memos_list() {
    let l = CatalogLane::new(CatalogTable::new(vec![fake("binance")]), CATALOG_TTL);
    let t0 = Instant::now();
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    let kept: Arc<[Instrument]> =
        vec![instrument("binance", "BTCUSDT"), instrument("binance", "ETHUSDT")].into();
    l.remember("binance", Arc::clone(&kept), t0);
    for _ in 0..3 {
        match l.admit("binance", t0) {
            CatalogAdmission::Cached(list) => assert!(Arc::ptr_eq(&list, &kept)),
            other => panic!("a fresh memo must answer, got {other:?}"),
        }
    }
    let listed = l.list("binance").expect("the memo answers");
    assert!(Arc::ptr_eq(&listed, &kept));
    assert_eq!(listed[1].raw_symbol, "ETHUSDT");
}

#[test]
fn the_memo_expires_at_the_ttl_and_the_venue_is_asked_again() {
    let l = lane();
    let t0 = Instant::now();
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    l.remember("binance", vec![instrument("binance", "BTCUSDT")].into(), t0);
    // One millisecond before the TTL: still cached.
    let almost = t0 + CATALOG_TTL - Duration::from_millis(1);
    assert_matches!(l.admit("binance", almost), CatalogAdmission::Cached(_));
    // At the TTL: the memo is stale, and the bucket has long since refilled.
    assert_eq!(l.admit("binance", t0 + CATALOG_TTL), CatalogAdmission::Fetch);
}

/// **A box without the `config.datahub_catalog_ttl_secs` row keeps the six hours it always had**,
/// and a box with one gets exactly the seconds it wrote — no rounding, no clamp (the range is
/// `vike-config`'s to refuse, and `catalog_ttl` reads what got through).
#[test]
fn the_ttl_row_is_the_memo_and_no_row_is_six_hours() {
    assert_eq!(catalog_ttl(None), CATALOG_TTL);
    assert_eq!(CATALOG_TTL, Duration::from_secs(6 * 60 * 60), "the default is six hours");
    assert_eq!(catalog_ttl(Some(600)), Duration::from_secs(600));
    assert_eq!(lane().ttl(), CATALOG_TTL, "the test lane is the default lane");

    let l = CatalogLane::new(CatalogTable::new(Vec::new()), catalog_ttl(Some(600)));
    assert_eq!(l.ttl(), Duration::from_secs(600));
    let t0 = Instant::now();
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    l.remember("binance", vec![instrument("binance", "BTCUSDT")].into(), t0);
    // One millisecond before the row's TTL: still cached. At it: stale, and the venue is asked again
    // (the bucket has refilled by then, so the TTL is the only thing that decided).
    let almost = t0 + Duration::from_secs(600) - Duration::from_millis(1);
    assert_matches!(l.admit("binance", almost), CatalogAdmission::Cached(_));
    assert_eq!(l.admit("binance", t0 + Duration::from_secs(600)), CatalogAdmission::Fetch);
    // ...and the default lane at those same instants is still serving from memory.
    let d = lane();
    assert_eq!(d.admit("binance", t0), CatalogAdmission::Fetch);
    d.remember("binance", vec![instrument("binance", "BTCUSDT")].into(), t0);
    assert_matches!(d.admit("binance", t0 + Duration::from_secs(600)), CatalogAdmission::Cached(_));
}

/// **The TTL row's range is `vike-config`'s, and this lane's floor is built from it**
/// ([`CATALOG_TTL_FLOOR`]; the compile-time assertion beside `CATALOG_TTL` holds it at or above
/// what the burst can stand behind). The floor is eight minutes, the ceiling a week, and the default
/// is a value the range takes, so writing it back to the row is legal.
#[test]
fn the_ttl_row_range_is_this_lanes_floor_and_holds_the_default() {
    let range = vike_config::config::DATAHUB_CATALOG_TTL_SECS;
    assert_eq!(CATALOG_TTL_FLOOR, Duration::from_secs(480), "the floor is eight minutes");
    assert_eq!(u64::from(*range.end()), 7 * 24 * 60 * 60, "the ceiling is one week");
    assert!(range.contains(&u32::try_from(CATALOG_TTL.as_secs()).unwrap()));
}

#[test]
fn a_failed_fetch_memoizes_nothing_so_a_blip_is_not_six_hours_of_refusal() {
    // `remember` is called only on success — asserted by NOT calling it, which is the shape the
    // server's verb takes.
    let l = lane();
    let t0 = Instant::now();
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    assert_eq!(l.cached_venues(), 0, "a fetch that failed must leave no memo");
    // The second token is still there for the retry.
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
}

#[test]
fn the_burst_is_exhausted_then_refills_one_token_per_period() {
    let l = lane();
    let t0 = Instant::now();
    for _ in 0..CATALOG_VENUE_BURST {
        assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    }
    match l.admit("binance", t0) {
        CatalogAdmission::Refused(why) => {
            assert!(why.contains("budget is spent"), "{why}");
            assert!(why.contains("order-signing daemon"), "the reason is named: {why}");
        }
        other => panic!("the next fetch must be refused, got {other:?}"),
    }
    let t1 = t0 + CATALOG_VENUE_REFILL;
    assert_eq!(l.admit("binance", t1), CatalogAdmission::Fetch);
    assert_matches!(l.admit("binance", t1), CatalogAdmission::Refused(_));
}

#[test]
fn polling_faster_than_the_refill_still_accrues_tokens() {
    // The bucket bug this `take` is written against: advancing `last_refill` to `now` on every
    // call would discard the remainder, so a caller polling every 10 s against a 60 s period
    // would never accrue anything.
    let l = lane();
    let t0 = Instant::now();
    for _ in 0..CATALOG_VENUE_BURST {
        assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    }
    let mut got = None;
    for s in (10..=70).step_by(10) {
        if l.admit("binance", t0 + Duration::from_secs(s)) == CatalogAdmission::Fetch {
            got = Some(s);
            break;
        }
    }
    assert_eq!(got, Some(CATALOG_VENUE_REFILL.as_secs()), "a token must accrue on schedule");
}

#[test]
fn the_buckets_are_per_venue_so_the_heavy_venues_cannot_starve_binance() {
    // The first of `CATALOG_VENUE_REFILL`'s three "real work" properties, held rather than
    // asserted in prose: polymarket's 40-page walk spends polymarket's budget.
    let l = lane();
    let t0 = Instant::now();
    for _ in 0..CATALOG_VENUE_BURST {
        assert_eq!(l.admit("polymarket", t0), CatalogAdmission::Fetch);
    }
    assert_matches!(l.admit("polymarket", t0), CatalogAdmission::Refused(_));
    assert_eq!(l.admit("binance", t0), CatalogAdmission::Fetch);
    assert_eq!(l.admit("okx", t0), CatalogAdmission::Fetch);
}

#[test]
fn the_memo_is_one_entry_per_venue_not_per_request() {
    // The declared residue bound: this state is bounded by the TABLE's length, whatever a
    // client does. A thousand asks over three venues leave three entries.
    let l = lane();
    let t0 = Instant::now();
    for v in ["binance", "okx", "bybit"] {
        l.remember(v, vec![instrument(v, "X")].into(), t0);
    }
    for _ in 0..1_000 {
        for v in ["binance", "okx", "bybit"] {
            let _ = l.admit(v, t0);
        }
    }
    assert_eq!(l.cached_venues(), 3, "the memo must not grow with request count");
}

/// **The catalog lane names no venue bridge.** Decision 0164: the providers are the gatewayhub's, and
/// `catalog.rs` holds the bounds and a `CatalogProviderGateway` per roster venue, nothing that dials a venue
/// from this process. A STRUCTURAL pin, and why it cannot be a behavioural one: a bridge path in code
/// would still list correctly, only from the wrong process. It reads the sibling file's code lines
/// (comments excluded).
#[test]
fn the_catalog_lane_names_no_venue_bridge() {
    let src = include_str!("catalog.rs");
    let code = src
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for bridge in
        "binance bybit okx aster hyperliquid polymarket dukascopy fxcm deribit oanda".split(' ')
    {
        let path = format!("vike_{bridge}::");
        assert!(
            !code.contains(&path),
            "catalog.rs names `{path}` in code: the providers are the gatewayhub's"
        );
    }
    assert!(
        code.contains("CatalogProviderGateway::open(") && code.contains("CATALOG_VENUES"),
        "the production table is the client's roster, one `CatalogProviderGateway` per venue"
    );
}

/// The production table over a LIVE (loopback) gatewayhub: the testkit's real server around scripted
/// lanes, dialled by the client crate's real `CatalogProviderGateway`.
mod over_the_gatewayhub {
    use super::*;
    use vike_catalog::{CatalogMode, CatalogProvider};
    use vike_datahub_client::catalog::CATALOG_MAX_INSTRUMENTS;
    use vike_gatewayhub::testkit::data::DataLaneScript;
    use vike_gatewayhub::testkit::gateway::LoopbackGateway;
    use vike_gatewayhub::testkit::rest::{Answer, FetchCall, RestLaneScript};
    use vike_gatewayhub_client::catalog::{CATALOG_VENUES, CatalogProviderGateway};
    use vike_gatewayhub_client::client::GatewayLink;
    use vike_gatewayhub_client::proto::FetchWhat;
    use vike_hub_protocol::auth::HubKeys;
    use vike_model::AssetClass;

    /// `n` distinct instruments of `venue`.
    fn listing(venue: &str, n: usize) -> Vec<Instrument> {
        (0..n).map(|i| instrument(venue, &format!("SYM{i}USDT"))).collect()
    }

    /// Every roster venue scripted with its own, differently sized listing (the venue at position `i`
    /// lists `i + 1` instruments), so a listing answered by the WRONG venue cannot pass for the right
    /// one. Scripted before the gateway starts: the server reads the lane's facts once.
    fn scripted_all() -> RestLaneScript {
        CATALOG_VENUES.iter().enumerate().fold(RestLaneScript::new(), |rest, (i, venue)| {
            rest.with_catalog(
                venue,
                vec![AssetClass::CryptoSpot],
                CatalogMode::Enumerable,
                listing(venue, i + 1),
            )
        })
    }

    fn keyless_link(addr: String) -> GatewayLink {
        GatewayLink::new(addr, HubKeys::new(Vec::new(), Vec::new()))
    }

    /// **Membership and order are the in-process table's**: the public providers (deribit among them since
    /// DER-2), then the two held broker lists (oanda, ctrader; decision 0062's 2026-11-13 amendment) and
    /// ig's list read over a held session (2026-11-16),
    /// in the order a `NotServed` refusal prints them — and each one lists through the hop
    /// exactly what its venue answered, as ONE ordinary (non-credentialed) catalog fetch.
    #[test]
    fn the_table_holds_the_public_lists_then_the_held_brokers_and_each_lists_through_the_hop() {
        let rest = scripted_all();
        let gw = LoopbackGateway::start(DataLaneScript::new(&[]), rest.clone());
        let table = real_catalog_table(&gw.link(), false);

        // The table's order, spelled as one string.
        let old: Vec<&str> =
            "binance bybit okx aster hyperliquid polymarket deribit dukascopy fxcm oanda ctrader ig"
                .split(' ')
                .collect();
        assert_eq!(table.supported(), old);
        assert_eq!(table.supported(), CATALOG_VENUES.to_vec());
        for &venue in vike_model::VENUES {
            assert_eq!(
                table.get(venue).is_some(),
                catalog_availability(venue).is_served(),
                "`{venue}`: the table serves exactly the served venues"
            );
        }

        for (i, venue) in old.iter().enumerate() {
            let list = (table.get(venue).expect("served"))()
                .unwrap_or_else(|e| panic!("`{venue}` must list through the hop: {e}"));
            assert_eq!(list, listing(venue, i + 1), "`{venue}` lists its own universe");
        }
        let asked: Vec<FetchCall> = old
            .iter()
            .map(|venue| FetchCall {
                what: FetchWhat::CatalogList { venue: (*venue).to_string() },
                credentialed: false,
            })
            .collect();
        assert_eq!(rest.fetches(), asked, "one keyless catalog fetch per venue, in order");
    }

    /// **The cap is the datahub's.** The daemon sends the provider's FULL answer (it is paged) and
    /// `list_via` cuts it, exactly where the in-process provider seam did: the head is kept, in order.
    #[test]
    fn the_cap_is_the_datahubs_and_the_daemon_sends_the_whole_universe() {
        let whole = CATALOG_MAX_INSTRUMENTS + 7;
        let rest = RestLaneScript::new().with_catalog(
            "polymarket",
            vec![AssetClass::CryptoSpot],
            CatalogMode::Enumerable,
            listing("polymarket", whole),
        );
        let gw = LoopbackGateway::start(DataLaneScript::new(&[]), rest);
        let link = gw.link();

        let daemon_sent = CatalogProviderGateway::open(link.clone(), "polymarket")
            .expect("describe")
            .list_instruments()
            .expect("list");
        assert_eq!(daemon_sent.len(), whole, "the daemon truncates nothing");

        let table = real_catalog_table(&link, false);
        let kept = (table.get("polymarket").expect("served"))().expect("list");
        assert_eq!(kept.len(), CATALOG_MAX_INSTRUMENTS, "the datahub cuts at its own cap");
        assert!(
            kept[..] == daemon_sent[..CATALOG_MAX_INSTRUMENTS],
            "...and keeps the head in order"
        );
    }

    /// **A failing venue prints the words it printed in-process.** The daemon sends the provider's
    /// inner text; `CatalogError`'s `Display` re-adds `catalog error: ` in `list_via`, so the string
    /// the server wraps into `catalog {venue}: ...` is byte-identical to the old one. A failure is an
    /// `Err`, never an empty listing, and it leaves the other venues listing.
    #[test]
    fn a_failing_venue_prints_the_words_the_in_process_provider_printed() {
        let rest = scripted_all().with_catalog_list(
            "bybit",
            Answer::fetch_error("HTTP 503 from the exchangeInfo endpoint"),
        );
        let gw = LoopbackGateway::start(DataLaneScript::new(&[]), rest);
        let table = real_catalog_table(&gw.link(), false);

        let err = (table.get("bybit").expect("served"))().expect_err("the venue failed");
        assert_eq!(
            err,
            CatalogNotListed::Failed(
                "catalog error: HTTP 503 from the exchangeInfo endpoint".to_string()
            )
        );
        assert_eq!(
            (table.get("okx").expect("served"))().expect("okx is unaffected"),
            listing("okx", 3)
        );
    }

    /// **A held-session venue the daemon holds no session for is `NoSession`, through the real hop**: the
    /// daemon's `Refused` keeps its words and its kind for fxcm, so the lane answers the routine refusal and
    /// the kept list is untouched. The same `Refused` from a PUBLIC venue stays a failure with its words: only
    /// a held-session venue has a session to lack.
    #[test]
    fn a_held_session_venue_with_no_session_is_no_session_through_the_hop() {
        let rest = scripted_all()
            .with_catalog_list(
                "fxcm",
                Answer::refused("no fxcm account's reconcile session is open"),
            )
            .with_catalog_list("okx", Answer::refused("okx refused"));
        let gw = LoopbackGateway::start(DataLaneScript::new(&[]), rest);
        let table = real_catalog_table(&gw.link(), false);

        assert_eq!(
            (table.get("fxcm").expect("served"))(),
            Err(CatalogNotListed::NoSession("no fxcm account's reconcile session is open".into()))
        );
        assert_eq!(
            (table.get("okx").expect("served"))(),
            Err(CatalogNotListed::Failed("catalog error: okx refused".into()))
        );

        let lane = CatalogLane::new(table, CATALOG_TTL);
        assert_eq!(
            crate::server::catalog_outcome("fxcm", Some(&lane)),
            Ok(vike_datahub_client::catalog::CatalogOutcome::Refused(
                vike_datahub_client::catalog::CatalogRefusal::NeedsCredentials
            ))
        );
    }

    /// **A dead or unkeyed daemon is an error that names the gatewayhub, never an empty listing**
    /// (drift register R12: an empty list is a legitimate venue fact the picker would store). The
    /// unkeyed link is the production shape until the hub keys are provisioned: nothing is dialled.
    #[test]
    fn an_unreachable_or_unkeyed_daemon_is_an_error_never_an_empty_listing() {
        let mut gw = LoopbackGateway::start(DataLaneScript::new(&[]), scripted_all());
        let link = gw.link();
        let addr = gw.address_string();
        gw.stop().expect("stop the gateway");

        let table = real_catalog_table(&link, false);
        for venue in table.supported() {
            let err = (table.get(venue).expect("served"))()
                .expect_err("nothing is listening")
                .to_string();
            assert!(err.starts_with("catalog error: gatewayhub "), "`{venue}`: {err}");
            assert!(err.contains(&addr), "`{venue}` names the address it dialled: {err}");
        }

        let table = real_catalog_table(&keyless_link(addr.clone()), false);
        let err =
            (table.get("binance").expect("served"))().expect_err("no key, no dial").to_string();
        // The door's refusal: its one id, then the gatewayhub and its address once.
        assert!(err.starts_with("catalog error: error [hub.access.denied]: gatewayhub "), "{err}");
        assert_eq!(err.matches(&addr).count(), 1, "{err}");
        assert!(err.contains("nothing was dialled"), "{err}");
    }

    /// **The HIP-3 flag is not silently dropped.** The wave-1 catalog verbs carry no per-request
    /// flag, so the daemon decides the hyperliquid universe; a flag that is ON here is announced once
    /// at build, and a flag that is off adds no line to a box that never had one.
    #[test]
    fn the_hip3_flag_is_announced_when_on_and_adds_no_line_when_off() {
        let link = keyless_link("127.0.0.1:1".to_string());

        let (_, off) = vike_log::capture::captured(|| real_catalog_table(&link, false));
        assert!(off.is_empty(), "flag off: no line about it: {off:?}");

        let (_, on) = vike_log::capture::captured(|| real_catalog_table(&link, true));
        assert_eq!(on.len(), 1, "flag on: announced once: {on:?}");
        assert_eq!(on[0].level, tracing::Level::INFO);
        assert!(on[0].message.contains("flags.hyperliquid_hip3"), "{}", on[0].message);
        assert!(on[0].message.contains("127.0.0.1:1"), "it names the daemon: {}", on[0].message);
    }
}
