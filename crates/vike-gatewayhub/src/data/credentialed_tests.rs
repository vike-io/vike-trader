//! The credentialed stream lane: which account it logs in as, what it refuses, and that no value
//! travels. The four real constructors are exercised where they are network-free (alpaca, ig and oanda
//! construct without dialling; ctrader's handshake is synchronous and is never built here).

use std::sync::Mutex;

use vike_data::RecordingSink;
use vike_marketdata::Symbol;
use vike_marketdata::test_support::bar_interval;
use vike_model::AccountTier;
use vike_secrets::account_credentials::CredentialRegistry;
use vike_secrets::account_directory::AccountDirectory;
use vike_secrets::{AccountRow, AccountRows};

use super::*;

/// A source that hands out a fixed directory.
struct Fixed(Mutex<Option<AccountDirectory>>);

impl AccountSource for Fixed {
    fn directory(&self, _venue: &str) -> AccountDirectory {
        self.0.lock().unwrap().clone().expect("a directory")
    }
}

fn fixed(directory: AccountDirectory) -> Arc<dyn AccountSource> {
    Arc::new(Fixed(Mutex::new(Some(directory))))
}

fn row(id: i64, venue: &str, tier: AccountTier) -> AccountRow {
    AccountRow {
        id,
        venue: venue.to_string(),
        tier,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    }
}

fn directory(rows: Vec<AccountRow>, book: CredentialRegistry) -> AccountDirectory {
    AccountDirectory::from_rows(AccountRows::Known(rows), None).with_credentials(book)
}

fn sink() -> Arc<dyn DataClientSink> {
    Arc::new(RecordingSink::default())
}

/// The roster the lane advertises is the registry's, in order.
#[test]
fn the_lane_serves_the_registry_roster() {
    let lane = CredentialedStreamLane::over(
        fixed(AccountDirectory::unread()),
        Box::new(|_, _, _| Err("never built".into())),
    );
    let mut roster = owned(RosterLane::CredentialedStream);
    // ibkr's stream links the bridge: a build without the `ibkr` feature does not advertise it.
    roster.retain(|venue| venue != "ibkr" || cfg!(feature = "ibkr"));
    // fxcm's stream polls the session the `trade` build's trade lane registers: no other build advertises it.
    roster.retain(|venue| venue != "fxcm" || cfg!(feature = "trade"));
    assert_eq!(lane.venues(), roster);
    assert_eq!(lane.venues()[..4], ["alpaca", "ctrader", "ig", "oanda"]);
    assert_eq!(lane.venues().contains(&"ibkr".to_string()), cfg!(feature = "ibkr"));
    assert_eq!(lane.venues().contains(&"fxcm".to_string()), cfg!(feature = "trade"));
    // dukascopy's stream logs in to nothing and links no bridge: every build advertises it (fxcm's follows it).
    assert!(lane.venues().contains(&"dukascopy".to_string()));
    let tail = if cfg!(feature = "trade") { "fxcm" } else { "dukascopy" };
    assert_eq!(lane.venues().last().map(String::as_str), Some(tail));
}

/// **The account choice is `data_feed_credentials`**: the lane hands the builder a directory and the
/// builder resolves through it, so the demo row wins, a `paper` row is the `data_only` fallback, and a
/// `live` row is never the feed's login.
#[test]
fn the_builder_resolves_the_demo_row_then_the_paper_row_and_never_the_live_row() {
    let seen: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let record = Arc::clone(&seen);
    let builder: CredentialedStreamClientBuilder = Box::new(move |venue, _sink, dir| {
        record
            .lock()
            .unwrap()
            .push(dir.data_feed_credentials(venue).get("API_KEY").map(str::to_string));
        Err("recorded".into())
    });

    let mut book = CredentialRegistry::new();
    book.insert_account(1, "API_KEY", "demo-key");
    book.insert_account(2, "API_KEY", "live-key");
    let both = directory(
        vec![row(1, "oanda", AccountTier::Demo), row(2, "oanda", AccountTier::Live)],
        book,
    );
    let lane = CredentialedStreamLane::over(fixed(both), builder);
    assert_eq!(lane.open("oanda", sink()).err().as_deref(), Some("recorded"));

    let mut book = CredentialRegistry::new();
    book.insert_account(3, "API_KEY", "paper-key");
    let paper_only = directory(vec![row(3, "oanda", AccountTier::Paper)], book);
    let builder: CredentialedStreamClientBuilder = {
        let record = Arc::clone(&seen);
        Box::new(move |venue, _s, dir| {
            record
                .lock()
                .unwrap()
                .push(dir.data_feed_credentials(venue).get("API_KEY").map(str::to_string));
            Err("recorded".into())
        })
    };
    let lane = CredentialedStreamLane::over(fixed(paper_only), builder);
    let _ = lane.open("oanda", sink());

    let mut book = CredentialRegistry::new();
    book.insert_account(4, "API_KEY", "live-only-key");
    let live_only = directory(vec![row(4, "oanda", AccountTier::Live)], book);
    let builder: CredentialedStreamClientBuilder = {
        let record = Arc::clone(&seen);
        Box::new(move |venue, _s, dir| {
            record
                .lock()
                .unwrap()
                .push(dir.data_feed_credentials(venue).get("API_KEY").map(str::to_string));
            Err("recorded".into())
        })
    };
    let _ = CredentialedStreamLane::over(fixed(live_only), builder).open("oanda", sink());

    assert_eq!(
        *seen.lock().unwrap(),
        vec![Some("demo-key".to_string()), Some("paper-key".to_string()), None],
        "demo wins, paper stands behind a data_only venue, a live row is never the feed's login"
    );
}

/// **Absent credentials refuse the open, naming the fields and the verbs that write them** (the
/// tradehub's `venue_plan.rs` refusals, moved), and carry no value.
#[test]
fn absent_credentials_refuse_each_venue_naming_its_fields() {
    let empty = directory(Vec::new(), CredentialRegistry::new());
    for (venue, fields) in [
        ("alpaca", &["CLIENT_ID", "CLIENT_SECRET", "ACCOUNT_ID"][..]),
        ("ctrader", &["CLIENT_ID", "CLIENT_SECRET", "ACCESS_TOKEN", "REFRESH_TOKEN"][..]),
        ("ig", &["API_KEY", "IDENTIFIER", "PASSWORD"][..]),
        ("oanda", &["API_KEY", "ACCOUNT_ID"][..]),
    ] {
        let err = build_credentialed(venue, sink(), &empty, None, &BTreeMap::new(), None)
            .err()
            .unwrap_or_else(|| panic!("{venue}: absent credentials built a client"));
        assert!(err.contains("CREDENTIALED"), "{venue}: {err}");
        assert!(err.contains("DEFAULT"), "{venue}: {err}");
        for field in fields {
            assert!(err.contains(field), "{venue}: the refusal must name {field}: {err}");
        }
        assert!(
            err.contains(&format!("--venue {venue}")) && err.contains("--tier demo"),
            "{venue}: the refusal names the verbs that write the fields: {err}"
        );
    }
}

/// A venue outside the table is refused naming the table, never built.
#[test]
fn a_venue_outside_the_roster_has_no_credentialed_stream() {
    let err = build_credentialed(
        "binance",
        sink(),
        &AccountDirectory::unread(),
        None,
        &BTreeMap::new(),
        None,
    )
    .err()
    .expect("binance is keyless");
    assert!(err.contains("alpaca, ctrader, ig, oanda, ibkr"), "{err}");
}

/// The three construct-without-dialling venues build a client from planted credentials, and a partial
/// set (one field missing) still refuses; the refusal carries no value.
#[test]
fn alpaca_ig_and_oanda_build_without_dialling_and_a_partial_set_refuses_without_a_value() {
    let mut book = CredentialRegistry::new();
    for (id, field, value) in [
        (1, "CLIENT_ID", "fake-alpaca-id"),
        (1, "CLIENT_SECRET", "fake-alpaca-secret"),
        (1, "ACCOUNT_ID", "fake-alpaca-acct"),
        (2, "API_KEY", "fake-ig-key"),
        (2, "IDENTIFIER", "fake-ig-ident"),
        (2, "PASSWORD", "fake-ig-pass"),
        (3, "API_KEY", "fake-oanda-token"),
        (3, "ACCOUNT_ID", "fake-oanda-acct"),
    ] {
        book.insert_account(id, field, value);
    }
    let d = directory(
        vec![
            row(1, "alpaca", AccountTier::Demo),
            row(2, "ig", AccountTier::Demo),
            row(3, "oanda", AccountTier::Demo),
        ],
        book,
    );
    for venue in ["alpaca", "ig", "oanda"] {
        let seeded = vike_secrets::venue_setting::seeded_venue_settings();
        let mut client = build_credentialed(venue, sink(), &d, None, &seeded, None)
            .unwrap_or_else(|e| panic!("{venue} did not build: {e}"));
        client.begin_shutdown();
        client.shutdown();
    }
    // The same complete sets with NO address row: ig and oanda refuse naming the missing row, never
    // the "no credentials" words.
    for venue in ["ig", "oanda"] {
        let err = build_credentialed(venue, sink(), &d, None, &BTreeMap::new(), None)
            .err()
            .unwrap_or_else(|| panic!("{venue}: built with no address row"));
        assert!(err.contains("venue_url") && !err.contains("CREDENTIALED"), "{venue}: {err}");
    }

    // An oanda account with its token but no account id: the pair is incomplete.
    let mut partial = CredentialRegistry::new();
    partial.insert_account(9, "API_KEY", "fake-secret-token-xyz");
    let d = directory(vec![row(9, "oanda", AccountTier::Demo)], partial);
    let err = build_credentialed("oanda", sink(), &d, None, &BTreeMap::new(), None)
        .err()
        .expect("incomplete");
    assert!(!err.contains("fake-secret-token-xyz"), "a value reached a refusal: {err}");
}

/// An unreadable store is a store FAULT in the refusal's own words, and the builder is never asked.
#[test]
fn an_unreadable_store_refuses_as_a_fault_and_never_reaches_the_builder() {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::create_dir_all(dir.path().join("db")).expect("the db directory");
    std::fs::write(vike_secrets::db_path_in(dir.path()), b"not a sqlite database at all")
        .expect("plant the garbage");
    let store = vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(dir.path())),
        vike_secrets::CredentialScope::Full,
    );
    let lane = CredentialedStreamLane::over(
        super::super::accounts::AccountSourceStore::source(store),
        Box::new(|_, _, _| panic!("the builder must not be asked of an unreadable store")),
    );
    let (result, events) = vike_log::capture::captured(|| lane.open("oanda", sink()));
    let err = result.err().expect("a refusal");
    assert!(err.contains("store fault") && err.contains("not an absent credential"), "{err}");
    assert!(
        events.iter().any(|e| e.level.to_string().to_ascii_uppercase().contains("ERROR")),
        "an unreadable store is logged at error"
    );
}

/// **Structural pins on the table's own text** (what a built client cannot show): one arm per roster
/// venue and no other, every arm resolves through the shared `creds`, the tier is the one constant, and
/// ctrader's handshake sits inside the arm (synchronous: the open's answer is the handshake's).
#[test]
fn the_table_has_one_arm_per_roster_venue_resolved_through_the_directory() {
    let src = include_str!("credentialed.rs");
    let body = &src[src.find("pub fn build_credentialed").expect("the fn")..];
    let body = &body[..body.find("#[cfg(test)]").expect("the tests")];
    let mut arms: Vec<&str> =
        body.lines().filter_map(|l| l.strip_prefix("        \"")?.split('"').next()).collect();
    arms.sort_unstable();
    let mut roster_sorted = roster(RosterLane::CredentialedStream).to_vec();
    roster_sorted.sort_unstable();
    assert_eq!(arms, roster_sorted, "the arms and the registry roster must be the same set");
    assert!(
        body.contains("directory.data_feed_credentials(venue)"),
        "the account choice moved whole"
    );
    assert_eq!(body.matches("FEED_TIER").count(), 5, "every arm logs in at the one tier constant");
    let ctrader =
        &body[body.find("\"ctrader\" =>").expect("the arm")..body.find("\"ig\" =>").expect("next")];
    assert!(ctrader.contains("feed::connect("), "ctrader's handshake is inside its arm");
    assert!(ctrader.contains("with_rotation_home"), "ctrader rotates into the declared home");
    assert_eq!(FEED_TIER, AccountTier::Demo);
}

/// **A synchronous open is bounded, so the gatewayhub's words are what the datahub's client reads.** ctrader's
/// handshake runs inside `DataOpen` (several replies, each up to the bridge's 15 s wait); past the budget
/// the open answers in words instead of leaving the caller to a bare "reply timed out" and a redial that
/// starts the handshake again. An answer in time comes through whole; a late one is dropped with its channel.
#[test]
fn a_synchronous_open_is_bounded_and_a_late_answer_is_dropped() {
    use std::time::{Duration, Instant};
    assert_eq!(bounded(Duration::from_secs(5), || 7), Ok(7));
    let started = Instant::now();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let late = bounded(Duration::from_millis(100), move || {
        // A minute, ended by the test: only an open that waited for it misses the bound below (an 800 ms handshake
        // against a 600 ms bound measured the box's pace).
        let _ = held.recv_timeout(Duration::from_secs(60));
        8
    });
    assert_eq!(
        late,
        Err(NoAnswer::TimedOut),
        "the open did not wait for a handshake past its budget"
    );
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    drop(release);
    // The budget sits under the wait of the client that asked (the protocol constant says so too).
    assert!(
        CTRADER_HANDSHAKE_BUDGET < vike_gatewayhub_client::proto::LOOKUP_REPLY_TIMEOUT,
        "the handshake budget must sit under the datahub client's open-reply wait"
    );
}

/// **A handshake that crashes is not "slow"**: the thread panicking reads as `Panicked`, which the arm words as a
/// bug to report, where it used to be the same "did not finish within 12 s" a slow venue gets.
#[test]
fn a_handshake_that_panics_is_not_a_timeout() {
    use std::time::Duration;
    // The panic is expected and reported by the default hook on stderr; the answer is what is asserted.
    let r: Result<u8, NoAnswer> = bounded(Duration::from_secs(5), || panic!("a scripted crash"));
    assert_eq!(r, Err(NoAnswer::Panicked));
}

/// **Abandoned handshakes cannot pile up**: past the cap a new open is refused in words (with how many are
/// still running) instead of starting another thread and a concurrent login on the account, and a place is given
/// back when its handshake ends. On a gauge of its own, so the process-wide count is not shared with other tests.
#[test]
fn abandoned_handshakes_are_capped_and_give_their_place_back() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};
    static GAUGE: AtomicUsize = AtomicUsize::new(0);
    let release = Arc::new(AtomicBool::new(false));
    let started = Arc::new(Barrier::new(3));
    for _ in 0..2 {
        let (release, started) = (Arc::clone(&release), Arc::clone(&started));
        let r = bounded_in(&GAUGE, 2, Duration::from_millis(30), move || {
            started.wait();
            while !release.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        assert_eq!(r, Err(NoAnswer::TimedOut), "abandoned after its budget");
    }
    started.wait(); // both handshake threads are running now
    assert_eq!(GAUGE.load(Ordering::SeqCst), 2);
    assert_eq!(
        bounded_in(&GAUGE, 2, Duration::from_secs(1), || 1),
        Err(NoAnswer::TooMany(2)),
        "the third is refused, naming how many run"
    );
    assert_eq!(GAUGE.load(Ordering::SeqCst), 2, "a refusal takes no place");
    release.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(10);
    while GAUGE.load(Ordering::SeqCst) != 0 {
        assert!(Instant::now() < deadline, "the places were never given back");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(bounded_in(&GAUGE, 2, Duration::from_secs(5), || 9), Ok(9));
}

/// ibkr's price stream (any-symbol, decision 0174): the `ibkr` build only, because the stream links the bridge.
#[cfg(feature = "ibkr")]
mod ibkr_stream {
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VenueUrls};

    use super::*;

    /// The demo tier's gateway addresses (`venue_url` rows): a loopback socket at `port`, as ibkr's
    /// entry of the daemon's settings.
    fn gateway(port: u16) -> BTreeMap<String, VenueSettings> {
        let socket = format!("127.0.0.1:{port}");
        let (demo, trade) = (UrlType::Demo, UrlChannel::Trade);
        let rows = [
            ("ibkr", demo, trade, UrlProtocol::Socket, "gateway", socket.as_str()),
            ("ibkr", demo, trade, UrlProtocol::Rest, "cpapi", "https://127.0.0.1:5000"),
        ];
        let ibkr = VenueSettings::default().with_urls(VenueUrls::from_rows("ibkr", rows));
        BTreeMap::from([("ibkr".to_string(), ibkr)])
    }

    fn demo_account() -> AccountDirectory {
        let mut book = CredentialRegistry::new();
        book.insert_account(7, "ACCOUNT", "DU0000007");
        directory(vec![row(7, "ibkr", AccountTier::Demo)], book)
    }

    /// The ceiling for all holders together is the cap the stream holds itself to (`IBKR_ROW`'s number of quote streams), so a key past it
    /// meets the broker's cap refusal and not the stream's plain one.
    #[test]
    fn ibkrs_ceiling_is_the_cap_its_stream_holds_itself_to() {
        let limits = vike_gatewayhub_client::credentialed_limits::IBKR;
        assert_eq!(limits.max_streams, vike_execution::MAX_EXTRA_SYMBOLS);
    }

    /// An account with no ACCOUNT field refuses the open naming the field and the verbs that write it, and
    /// carries no value.
    #[test]
    fn an_ibkr_account_without_its_account_field_is_refused_in_words() {
        let err = build_credentialed(
            "ibkr",
            sink(),
            &directory(vec![row(7, "ibkr", AccountTier::Demo)], CredentialRegistry::new()),
            None,
            &BTreeMap::new(),
            None,
        )
        .err()
        .expect("no ACCOUNT field");
        for needle in ["CREDENTIALED", "DEFAULT", "ACCOUNT", "--venue ibkr", "--tier demo"] {
            assert!(err.contains(needle), "the refusal must name {needle}: {err}");
        }
    }

    /// **LAZY and bounded**: the stream is built from the DEFAULT demo account with NOTHING dialled (a listener
    /// on the gateway rows' address sees no connection), refuses every verb but quotes by name, and its first
    /// quote subscription dials the gateway THE TIER'S ROWS name (here a closed port: refused at once, the
    /// words naming the address) through the gate's data lane.
    #[test]
    fn the_ibkr_stream_dials_nothing_until_a_symbol_is_asked_for_and_then_the_rows_gateway() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        listener.set_nonblocking(true).expect("non-blocking");
        let port = listener.local_addr().expect("bound").port();
        let mut client =
            build_credentialed("ibkr", sink(), &demo_account(), None, &gateway(port), None)
                .unwrap_or_else(|e| panic!("ibkr did not build: {e}"));
        assert!(
            matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "building the stream dialled the gateway"
        );
        assert!(
            client.subscribe_bars(Symbol::new("AAPL"), bar_interval("1m")).is_err(),
            "quotes only"
        );
        assert!(client.subscribe_trades(Symbol::new("AAPL")).is_err(), "quotes only");
        assert!(client.subscribe_book(Symbol::new("AAPL")).is_err(), "quotes only");
        client.begin_shutdown();
        client.shutdown();
        assert!(
            matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "a refused verb and a shutdown dial nothing"
        );

        // Port 1 nothing listens on (and no test's listener can be handed, as a released port can
        // be): the first quote subscription is the first dial.
        let mut client =
            build_credentialed("ibkr", sink(), &demo_account(), None, &gateway(1), None)
                .unwrap_or_else(|e| panic!("ibkr did not build: {e}"));
        let why =
            client.subscribe_quotes(Symbol::new("AAPL")).expect_err("nothing listens").to_string();
        assert!(why.contains("127.0.0.1:1"), "the rows' gateway was dialled: {why}");
        client.shutdown();
    }
}

/// **dukascopy's price stream logs in to NOTHING** (any-symbol, decision 0174): it builds from a directory that
/// was never read, with no account row and no credential, and a subscription with no sidecar on the process's
/// price bus (this test process starts none) is refused in words. The sidecar is the trade lane's; this stream
/// never starts one.
#[test]
fn dukascopys_stream_logs_in_to_nothing_and_refuses_without_a_sidecar() {
    // The stream subscribes `EURUSD` on its kept row's wire name (decision 0290): the bridge's fixture list, so the
    // refusal is the missing sidecar's.
    vike_dukascopy::test_support::hold_kept_list_for_tests();
    assert_built_from_nothing_quotes_only_and_refused_naming(
        "dukascopy",
        "no JForex sidecar is running",
    );
}

/// `venue`'s stream builds from a directory that was never read (no account row, no credential), serves
/// quotes only, and refuses a quote subscription with the words `missing` (the trade lane's process-local
/// piece it rides, which this test process never starts).
fn assert_built_from_nothing_quotes_only_and_refused_naming(venue: &str, missing: &str) {
    let mut client = build_credentialed(
        venue,
        sink(),
        &AccountDirectory::unread(),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap_or_else(|e| panic!("{venue} did not build from nothing: {e}"));
    let why = client
        .subscribe_quotes(Symbol::new("EURUSD"))
        .expect_err("nothing in this process to quote from")
        .to_string();
    assert!(why.contains(missing), "{why}");
    assert!(
        client.subscribe_bars(Symbol::new("EURUSD"), bar_interval("1m")).is_err(),
        "quotes only"
    );
    assert!(client.subscribe_trades(Symbol::new("EURUSD")).is_err(), "quotes only");
    assert!(client.subscribe_book(Symbol::new("EURUSD")).is_err(), "quotes only");
    client.begin_shutdown();
    client.shutdown();
}

/// **fxcm's price stream logs in to NOTHING either** (any-symbol, decision 0174): it builds from a directory that
/// was never read, with no account row and no credential, and a subscription with no reconcile session in this
/// process (this test process registers none under the default account) is refused in words. The session is the
/// trade lane's; this stream never opens one.
#[test]
fn fxcms_stream_logs_in_to_nothing_and_refuses_without_a_reconcile_session() {
    assert_built_from_nothing_quotes_only_and_refused_naming(
        "fxcm",
        "no reconcile session is running",
    );
}
