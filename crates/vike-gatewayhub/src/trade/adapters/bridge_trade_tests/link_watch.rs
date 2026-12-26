//! The supervised link (decision 0164 verdict 7(b)): which bridges are watched, the tier's port, the fresh rows, the cpapi backend and the FX week.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use vike_secrets::account_directory::AccountDirectory;
use vike_secrets::venue_setting::VenueSettings;
use vike_secrets::{AccountRow, AccountRows, VenueSettingRow};

use super::*;

fn ibkr_row(id: i64, tier: AccountTier, active: bool) -> AccountRow {
    AccountRow {
        id,
        venue: "ibkr".to_string(),
        tier,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol("ibkr").map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    }
}

fn directory(rows: Vec<AccountRow>) -> AccountDirectory {
    AccountDirectory::from_rows(AccountRows::Known(rows), None)
}

/// The demo tier's gateway ADDRESS, a loopback socket at `port` (the `venue_url` row, decision 0265).
fn gateway_rows(port: u16) -> BTreeMap<String, VenueSettings> {
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VenueUrls};
    let socket = format!("127.0.0.1:{port}");
    let row =
        ("ibkr", UrlType::Demo, UrlChannel::Trade, UrlProtocol::Socket, "gateway", socket.as_str());
    let urls = VenueUrls::from_rows("ibkr", [row]);
    BTreeMap::from([("ibkr".to_string(), VenueSettings::default().with_urls(urls))])
}

fn lane_over(
    accounts: &AccountDirectory,
    settings: &BTreeMap<String, VenueSettings>,
) -> TradeLaneBridge {
    TradeLaneBridge::new(&super::SPEAKS_REG, HashMap::new(), accounts, settings)
}

/// The PRODUCTION table over `accounts` and `settings`: a supervised link is each registry bridge's own declaration
/// (`VenueAdapter::link_probe`), so only the real rows can answer `link_watch`.
fn supervising_lane(
    accounts: &AccountDirectory,
    settings: &BTreeMap<String, VenueSettings>,
) -> TradeLaneBridge {
    TradeLaneBridge::new(crate::registry::trade::REGISTRY, HashMap::new(), accounts, settings)
}

/// The venues whose bridge declares its session supervised, in a build that carries their adapter.
fn supervised() -> Vec<&'static str> {
    [cfg!(feature = "ibkr").then_some("ibkr"), cfg!(feature = "fxcm").then_some("fxcm")]
        .into_iter()
        .flatten()
        .collect()
}

#[cfg(any(feature = "fxcm", feature = "ibkr"))]
fn saturday() -> i64 {
    vike_model::time::parse_utc_timestamp_ms("2026-11-21T12:00:00Z").expect("an instant")
}

#[cfg(feature = "fxcm")]
fn wednesday() -> i64 {
    vike_model::time::parse_utc_timestamp_ms("2026-11-18T12:00:00Z").expect("an instant")
}

/// Only a bridge that DECLARES its session supervised is given a watch (decision 0164 verdict 7(b), amended
/// 2026-11-21: `VenueAdapter::link_probe`, never a venue name in the daemon): IBKR's gateway and FXCM's ForexConnect
/// session. Every other bridge owns its reconnect, and the daemon adds none.
#[test]
fn only_the_bridges_that_declare_a_probe_are_supervised() {
    let lane = supervising_lane(&directory(vec![]), &gateway_rows(1));
    assert!(lane.link_watch(account_key("binance"), AccountTier::Demo, &start()).is_none());
    for venue in supervised() {
        assert!(
            lane.link_watch(account_key(venue), AccountTier::Demo, &start()).is_some(),
            "{venue}"
        );
    }
}

/// The two seams are separate: the daemon SUPERVISES only the sessions a bridge declares (`link_watch`: IBKR's
/// gateway, FXCM's ForexConnect session), and every venue whose connection row reports a path (all of the roster:
/// `vike_venues::venue_connection`'s `path_report`) is REPORTED (`venue_link`, a reading that rebuilds nothing) off
/// the ONE cell its bridge writes, `vike_bridge_core::venue_link::venue_link`, found by the start's route key. A cell
/// nobody wrote to is not known (no report, never up), and another account's cell is its own. IBKR and FXCM are
/// both: the daemon supervises the gateway's port and the SDK's final states, and each bridge reports its own path.
/// That each bridge WRITES the cell is its own tests' (and `venue_connection_sites_gate`'s).
#[test]
fn the_venues_that_report_a_path_are_not_supervised_and_the_supervised_ones_report_theirs() {
    use vike_bridge_core::venue_link::{VenueLinkState, venue_link};
    let lane = lane_over(&directory(vec![]), &gateway_rows(1));
    let supervising = supervising_lane(&directory(vec![]), &gateway_rows(1));
    for &venue in vike_model::VENUES {
        let route = vike_execution::testing::account_key(&format!("{venue}#SLINKONE"));
        let mine = AdapterStart { route_key: route, ..start() };
        let reporting = account_key(venue);
        let report = lane
            .venue_link(reporting, AccountTier::Demo, &mine)
            .expect("every roster venue reports");
        assert_eq!(report(), None, "{venue}: nothing said yet is not up");
        venue_link(route).set(VenueLinkState::Up, None);
        assert_eq!(report(), Some(VenueLinkWire::working()), "{venue}: the cell's word");
        let theirs = AdapterStart {
            route_key: vike_execution::testing::account_key(&format!("{venue}#SLINKTWO")),
            ..start()
        };
        let other = lane.venue_link(reporting, AccountTier::Demo, &theirs).expect("reports");
        assert_eq!(other(), None, "{venue}: another account's cell is its own");
        assert_eq!(
            supervising.link_watch(reporting, AccountTier::Demo, &start()).is_some(),
            supervised().contains(&venue),
            "{venue}: only a declared session is supervised; every other bridge heals its path itself"
        );
    }
    let stranger = account_key("sim");
    assert!(
        lane.venue_link(stranger, AccountTier::Demo, &start()).is_none(),
        "an unknown venue reports nothing"
    );
}

/// **An ibkr account on the socket backend has IB hold its time release; one on the Client Portal does not**
/// (decision 0267's 2.6, `TradeLane::native_time_release`): read off the tier's `backend` row as a start resolves
/// it (no row is the socket), an account with no `ACCOUNT` field resolves nothing and answers `false`, and so
/// does every other venue.
#[cfg(feature = "ibkr")]
#[test]
fn an_ibkr_socket_account_holds_its_time_release_at_ibkr_and_a_client_portal_one_does_not() {
    let backend = |word: Option<&str>| {
        let rows: Vec<VenueSettingRow> = word
            .map(|w| VenueSettingRow {
                venue: "ibkr".into(),
                tier: Some(AccountTier::Demo),
                field: "backend".into(),
                value: w.into(),
            })
            .into_iter()
            .collect();
        // The tier's `backend` row beside the release's gateway addresses (decision 0265).
        let settings = VenueSettings::from_rows("ibkr", &rows)
            .with_urls(vike_venues::venue_urls::VenueUrls::seed("ibkr"));
        BTreeMap::from([("ibkr".to_string(), settings)])
    };
    let mut book = vike_secrets::account_credentials::CredentialRegistry::new();
    book.insert_account(1, "ACCOUNT", "DU1234567");
    let held = directory(vec![ibkr_row(1, AccountTier::Demo, true)]).with_credentials(book);
    let lane = |accounts: &AccountDirectory, word: Option<&str>| {
        TradeLaneBridge::new(&super::IBKR_REG, HashMap::new(), accounts, &backend(word))
    };
    let demo = account_key("ibkr");
    for (word, native) in [(None, true), (Some("socket"), true), (Some("cpapi"), false)] {
        assert_eq!(
            lane(&held, word).native_time_release(demo, AccountTier::Demo, &start()),
            native,
            "{word:?}"
        );
    }
    let bare = directory(vec![ibkr_row(1, AccountTier::Demo, true)]);
    assert!(
        !lane(&bare, None).native_time_release(demo, AccountTier::Demo, &start()),
        "no ACCOUNT field"
    );
    let other = account_key("binance");
    assert!(
        !lane(&held, None).native_time_release(other, AccountTier::Demo, &start()),
        "another venue"
    );
}

/// The watch probes the port the tier's rows name and asks the rows AGAIN at every call, through the
/// fresh-read source when the daemon built one.
#[cfg(feature = "ibkr")]
#[test]
fn the_watch_probes_the_tiers_port_and_reads_the_rows_fresh() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("port").port();
    let active = Arc::new(AtomicBool::new(true));
    let reads = Arc::new(AtomicUsize::new(0));
    let rows: super::super::bridge_trade::AccountDirectorySource = {
        let (active, reads) = (Arc::clone(&active), Arc::clone(&reads));
        Arc::new(move || {
            reads.fetch_add(1, Ordering::SeqCst);
            directory(vec![ibkr_row(1, AccountTier::Demo, active.load(Ordering::SeqCst))])
        })
    };
    // The snapshot the lane started with says the account is active and never changes.
    let started = directory(vec![ibkr_row(1, AccountTier::Demo, true)]);
    let lane = supervising_lane(&started, &gateway_rows(port)).with_account_rows(rows);
    let watch =
        lane.link_watch(account_key("ibkr"), AccountTier::Demo, &start()).expect("ibkr is watched");

    assert_eq!(watch.reachable(), Ok(()), "the fake gateway answers");
    assert_eq!(watch.tier_now(), Ok(AccountTier::Demo));
    active.store(false, Ordering::SeqCst);
    assert_eq!(
        watch.tier_now(),
        Err(ArmingBlock::AccountInactive),
        "an `active = 0` written after the start is what the next call sees"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 2, "each call re-read the rows");
    drop(listener);
    assert!(watch.reachable().is_err(), "the closed port is a loss");
}

/// Without a fresh source the predicate answers from the start's snapshot: it never invents a change.
#[cfg(feature = "ibkr")]
#[test]
fn without_a_fresh_source_the_snapshot_answers() {
    let started = directory(vec![ibkr_row(1, AccountTier::Demo, true)]);
    let lane = supervising_lane(&started, &gateway_rows(1));
    let watch = lane.link_watch(account_key("ibkr"), AccountTier::Demo, &start()).expect("watched");
    assert_eq!(watch.tier_now(), Ok(AccountTier::Demo));
    // The bridge's cadence (`vike_ibkr::gateway_watch`) is a schedule the reconnect loop runs on.
    assert!(watch.schedule().is_sane());
    assert_eq!(
        watch.schedule().first_wait,
        vike_venues::venue_timings::IBKR.exec().reconnect.unwrap().initial
    );
    // The parked words are the bridge's own.
    assert_eq!(watch.not_ready_words(), vike_ibkr::gateway_watch::GATEWAY_NOT_LOGGED_IN);
}

/// The venue-scoped two-tier conflict of decision 0140 (a demo row beside a live row) is read through
/// `account_tier`, so it stops the watch's predicate exactly as it stops an arm.
#[cfg(feature = "ibkr")]
#[test]
fn the_two_tier_conflict_is_the_predicates_answer() {
    let rows =
        directory(vec![ibkr_row(1, AccountTier::Demo, true), ibkr_row(2, AccountTier::Live, true)]);
    let lane = supervising_lane(&rows, &gateway_rows(1));
    let watch = lane.link_watch(account_key("ibkr"), AccountTier::Demo, &start()).expect("watched");
    assert_eq!(watch.tier_now(), Err(ArmingBlock::TierConflict));
}

/// `oauth` is a backend nothing connects through: there is no gateway to watch.
#[test]
fn an_oauth_backend_has_no_gateway_to_watch() {
    let rows = vec![VenueSettingRow {
        venue: "ibkr".into(),
        tier: Some(AccountTier::Demo),
        field: "BACKEND".into(),
        value: "oauth".into(),
    }];
    let settings = BTreeMap::from([("ibkr".to_string(), VenueSettings::from_rows("ibkr", &rows))]);
    let lane = supervising_lane(&directory(vec![]), &settings);
    assert!(lane.link_watch(account_key("ibkr"), AccountTier::Demo, &start()).is_none());
}

/// **FXCM's watch is its bridge's probe over the account's OWN cell** (by the start's route key), and its rebuild is
/// held to the FX week on the lane's clock: a final SDK state is the loss, a Saturday names Sunday's open, a Wednesday
/// and a lane with no clock hold nothing. A refused rebuild waits as a failed FXCM login does, and a parked start
/// says the daemon's own words.
#[cfg(feature = "fxcm")]
#[test]
fn the_fxcm_watch_reads_its_accounts_cell_and_holds_a_rebuild_to_the_fx_week() {
    use vike_bridge_core::venue_link::venue_link;
    let mine =
        AdapterStart { route_key: vike_execution::testing::account_key("fxcm#WATCHFX"), ..start() };
    let fxcm = account_key("fxcm");
    let rows = directory(vec![]);
    let held = supervising_lane(&rows, &gateway_rows(1)).with_fx_clock(Arc::new(saturday));
    let watch =
        held.link_watch(fxcm, AccountTier::Demo, &mine).expect("fxcm's session is supervised");
    assert_eq!(watch.lost(), None, "nothing said yet");
    venue_link(vike_execution::testing::account_key("fxcm#WATCHFX"))
        .set(vike_fxcm::account::venue_link::from_status(Some(4)), None);
    assert_eq!(watch.lost(), None, "the SDK's own reconnect is never raced");
    venue_link(vike_execution::testing::account_key("fxcm#WATCHFX"))
        .set(vike_fxcm::account::venue_link::from_status(Some(6)), None);
    assert_eq!(watch.lost().as_deref(), Some("the ForexConnect session is SessionLost"));
    assert_eq!(watch.reachable(), Ok(()));
    assert_eq!(
        watch.login_closed().as_deref(),
        Some("FX market closed: login at 2026-11-22T21:00:00Z"),
        "a Saturday holds the rebuild to Sunday's open"
    );
    assert!(watch.schedule().is_sane());
    assert_eq!(watch.schedule().first_wait, std::time::Duration::from_secs(30));
    assert_eq!(watch.not_ready_words(), crate::trade::lane::NOT_READY_WORDS);

    let open = supervising_lane(&rows, &gateway_rows(1)).with_fx_clock(Arc::new(wednesday));
    let watch = open.link_watch(fxcm, AccountTier::Demo, &mine).expect("supervised");
    assert_eq!(watch.login_closed(), None, "a Wednesday holds nothing");
    let unclocked = supervising_lane(&rows, &gateway_rows(1));
    let watch = unclocked.link_watch(fxcm, AccountTier::Demo, &mine).expect("supervised");
    assert_eq!(watch.login_closed(), None, "a lane with no clock holds nothing, as its starts");
}

/// **IBKR's supervision is never held by the FX week** (its book is not the FX week's: `session_for` answers it
/// always open), on the same Saturday clock: the move to the declared verb changes nothing for it.
#[cfg(feature = "ibkr")]
#[test]
fn the_ibkr_watch_is_never_held_by_the_fx_week() {
    let lane =
        supervising_lane(&directory(vec![]), &gateway_rows(1)).with_fx_clock(Arc::new(saturday));
    let watch = lane.link_watch(account_key("ibkr"), AccountTier::Demo, &start()).expect("watched");
    assert_eq!(watch.login_closed(), None);
    assert_eq!(watch.lost(), None, "the bridge reports its own death; the probe is the port");
}
