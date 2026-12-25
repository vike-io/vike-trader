//! **The `venues` and `catalog` one-shots as gatewayhub clients**, driven through their real entry
//! points (`venues_cli::run`, `catalog_cli::run`) over a project whose hub-key store and
//! `config.gatewayhub_addr` row point at the gatewayhub client crate's own fake gatewayhub, so every
//! claim is read off what the peer was ASKED and what the command did to its exit code and its settings-database row.
//!
//! * `venues` asks ONE `ArmingQuery`, under `Scope::Trade`; a gatewayhub that does not answer is exit
//!   1 (never an empty table, which would read as "no account runs").
//! * `catalog list` asks the gatewayhub per credentialed venue (`CredentialPresence`, `Scope::Read`).
//! * `catalog refresh` asks FIRST whether the keys are there (exit 3 when they are not, with no
//!   fetch), then fetches with `FetchCredentialed` of `CatalogList` under `Scope::Write` and records
//!   what came back; a fetch that fails or a gatewayhub that cannot be asked is exit 1 and writes
//!   nothing.
//!
//! The stdout of both commands is the renderers' (`venues_cli_parity_tests.rs` holds the screen
//! byte-identical); these hold the exit codes, the frames and the recorded row.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use vike_gatewayhub_client::proto::{
    ArmingRowWire, ArmingTableWire, FetchProgress, FetchRows, FetchState, FetchWhat, Request,
    Response,
};
use vike_hub_protocol::auth::Scope;
use vike_model::{
    AccountTier, ArmingBlock, Contract, CredentialPresence, GridSource, Instrument,
    VenueAdapterDeclarationView,
};
use vike_secrets::operator_instrument_list::{
    OperatorInstrumentList, read_operator_instrument_lists,
};
use vike_tradehub::{catalog_cli, venues_cli};

use vike_gatewayhub_client::test_support::{fake_peer, fake_trade_peer};

/// A project holding the three hub keys the fake peers verify (the gatewayhub's observe, control and
/// order-scope keys, under the names the key table gives them) and the address of the gatewayhub to
/// dial. Returns the project and the environment that points a command at it.
fn project(addr: &str) -> (tempfile::TempDir, HashMap<String, String>) {
    let dir = tempfile::tempdir().expect("a temp project");
    vike_secrets::create_store(dir.path().to_str()).expect("an empty settings database");
    let [observe, control] = vike_venues::credential_keys::gatewayhub_key_pair();
    let rows = [
        (observe.to_string(), "observe-key-of-the-tests".to_string()),
        (control.to_string(), "control-key-of-the-tests".to_string()),
        (
            vike_venues::credential_keys::gatewayhub_trade_key().to_string(),
            "trade-key-of-the-tests".to_string(),
        ),
    ];
    vike_secrets::save_credentials_to_store_unjournalled(
        dir.path(),
        vike_secrets::StoreTable::HubKey,
        &rows,
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .expect("plant the hub keys");
    vike_config::write_setting_row(
        dir.path(),
        "config.gatewayhub_addr",
        addr,
        Duration::from_millis(500),
    )
    .expect("plant the gatewayhub address");
    let env = HashMap::from([(
        vike_secrets::SETTINGS_DIR_ENV.to_string(),
        dir.path().display().to_string(),
    )]);
    (dir, env)
}

fn exit(code: u8) -> String {
    format!("{:?}", ExitCode::from(code))
}

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

/// The operator's recorded lists in the project's settings database.
fn recorded(dir: &Path) -> Vec<OperatorInstrumentList> {
    read_operator_instrument_lists(dir).expect("the settings database reads").0
}

// ---- venues -----------------------------------------------------------------------------------------

fn arming_table() -> ArmingTableWire {
    ArmingTableWire {
        properties: vec![(
            vike_model::Venue::Binance,
            VenueAdapterDeclarationView {
                adapter_present: true,
                addresses_accounts: true,
                takes_reconcile_trigger: false,
                grid_source: GridSource::NoGrid,
                process_exclusive: None,
                clock_declaration_word: vike_model::ClockDeclarationKind::Wired,
            },
        )],
        rows: vec![ArmingRowWire {
            venue: vike_model::Venue::Binance,
            label: vike_model::accounts::account_keys::AccountLabel::Default,
            tier: Some(AccountTier::Demo),
            effective: Some(AccountTier::Demo),
            block_word: ArmingBlock::None.into(),
            account_ids: vec![3],
            book: None,
        }],
        key_changed: Vec::new(),
        start_inputs: Default::default(),
    }
}

/// `venues` asks the gatewayhub ONE question under the Trade scope and prints what it gets.
#[test]
fn venues_asks_one_arming_query_under_the_trade_scope() {
    let peer = fake_trade_peer::TradePeer::start(fake_trade_peer::TradePeerConfig::new().with_rpc(
        |req| match req {
            Request::ArmingQuery => vec![Response::ArmingTable(Box::new(arming_table()))],
            other => vec![Response::Error(format!("unscripted: {other:?}"))],
        },
    ));
    let (dir, env) = project(&peer.address_string());
    let got = venues_cli::run(&env, Some(dir.path()), &args(&["--venue", "binance"]));
    assert_eq!(format!("{got:?}"), format!("{:?}", ExitCode::SUCCESS));
    let asks = peer.rpcs().iter().filter(|r| matches!(r, Request::ArmingQuery)).count();
    assert_eq!(asks, 1, "one ArmingQuery");
    assert_eq!(peer.auths(), vec![(Scope::Trade, true)], "signed with the order-scope key");
}

/// **A gatewayhub that does not answer is an ERROR, never an empty table.**
#[test]
fn venues_without_a_gatewayhub_is_exit_1_and_not_an_empty_screen() {
    let (dir, env) = project(&fake_peer::dead_address());
    let got = venues_cli::run(&env, Some(dir.path()), &args(&[]));
    assert_eq!(format!("{got:?}"), exit(1));
}

// ---- catalog ----------------------------------------------------------------------------------------

fn instrument(i: usize) -> Instrument {
    Instrument::new(
        vike_model::Venue::Alpaca,
        format!("SYM{i}"),
        "AAA",
        "USD",
        Contract::CryptoSpot,
    )
}

/// A healthy daemon's answers: `alpaca` has keys (the one CREDENTIALED venue since oanda and ctrader are listed
/// from a held session, decision 0062's 2026-11-13 amendment); a credentialed list of `listing` for alpaca.
fn catalog_peer(listing: Vec<Instrument>) -> fake_peer::FakePeer {
    catalog_peer_with(listing, CredentialPresence::Present)
}

/// [`catalog_peer`] whose alpaca presence is `alpaca`: `Absent` (no keys) or `NotNeeded` (no lane it serves).
fn catalog_peer_with(listing: Vec<Instrument>, alpaca: CredentialPresence) -> fake_peer::FakePeer {
    fake_peer::FakePeer::start(fake_peer::PeerConfig::new().with_rpc(move |req| match req {
        Request::CredentialPresence { venue } => {
            let presence = match venue.as_str() {
                "alpaca" => alpaca,
                _ => CredentialPresence::NotNeeded,
            };
            vec![fake_peer::Step::Send(Response::PresenceIs { presence })]
        }
        Request::FetchCredentialed { what: FetchWhat::CatalogList { .. }, .. } => {
            let pages: Vec<FetchRows> =
                FetchRows::Instruments(listing.clone()).into_pages(64 * 1024).collect();
            let n = u32::try_from(pages.len()).expect("a few pages");
            let mut steps = vec![fake_peer::Step::Send(Response::FetchProgress(FetchProgress {
                rid: 1,
                state: FetchState::Running,
                pages: 0,
                rows: 0,
                elapsed_ms: 1,
                next_in_ms: 100,
            }))];
            for (i, rows) in pages.into_iter().enumerate() {
                steps.push(fake_peer::Step::Send(Response::FetchPage {
                    rid: 1,
                    page: u32::try_from(i).expect("a few pages"),
                    rows,
                }));
            }
            steps.push(fake_peer::Step::Send(Response::FetchDone {
                rid: 1,
                pages: n,
                rows: listing.len() as u64,
            }));
            steps
        }
        other => vec![fake_peer::Step::Send(Response::Error(format!("unscripted: {other:?}")))],
    }))
}

/// `catalog list` asks per credentialed venue, under the Read scope, and succeeds.
#[test]
fn catalog_list_asks_the_gatewayhub_per_venue_under_the_read_scope() {
    let peer = catalog_peer(Vec::new());
    let (dir, env) = project(&peer.address_string());
    let got = catalog_cli::run(&env, Some(dir.path()), &args(&["list"]));
    assert_eq!(format!("{got:?}"), format!("{:?}", ExitCode::SUCCESS));
    let mut asked: Vec<String> = peer
        .requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::CredentialPresence { venue } => Some(venue),
            _ => None,
        })
        .collect();
    asked.sort();
    assert_eq!(asked, ["alpaca"], "one presence question per credentialed venue");
    assert!(
        peer.auths().iter().all(|(scope, ok)| *scope == Scope::Read && *ok),
        "{:?}",
        peer.auths()
    );
}

/// **No keys at the gatewayhub is exit 3 with NO fetch** — never an empty list recorded.
#[test]
fn catalog_refresh_with_no_keys_is_exit_3_and_fetches_nothing() {
    let peer = catalog_peer_with(vec![instrument(1)], CredentialPresence::Absent);
    let (dir, env) = project(&peer.address_string());
    let got = catalog_cli::run(&env, Some(dir.path()), &args(&["refresh", "alpaca"]));
    assert_eq!(format!("{got:?}"), exit(3));
    assert!(
        !peer.requests().iter().any(|r| matches!(r, Request::FetchCredentialed { .. })),
        "a venue with no keys is not fetched"
    );
    assert!(recorded(dir.path()).is_empty(), "and nothing is recorded");
}

/// **A refresh fetches with the operator's identity under the Write scope and records what came
/// back**, in the settings-database row the symbol picker reads.
#[test]
fn catalog_refresh_fetches_credentialed_under_the_write_scope_and_records_the_list() {
    let listing: Vec<Instrument> = (0..40).map(instrument).collect();
    let peer = catalog_peer(listing.clone());
    let (dir, env) = project(&peer.address_string());
    let got = catalog_cli::run(&env, Some(dir.path()), &args(&["refresh", "alpaca"]));
    assert_eq!(format!("{got:?}"), format!("{:?}", ExitCode::SUCCESS));

    let fetches: Vec<_> = peer
        .requests()
        .into_iter()
        .filter(|r| matches!(r, Request::FetchCredentialed { .. }))
        .collect();
    assert_eq!(fetches.len(), 1, "one credentialed fetch");
    assert!(
        matches!(&fetches[0], Request::FetchCredentialed { what: FetchWhat::CatalogList { venue }, .. } if venue == "alpaca")
    );
    assert!(peer.auths().contains(&(Scope::Write, true)), "{:?}", peer.auths());

    let rows = recorded(dir.path());
    let row = rows.iter().find(|r| r.venue == "alpaca").expect("alpaca is recorded");
    assert_eq!(row.instruments, listing);
    assert_eq!(row.qualifier, "demo");
    assert_eq!(rows.len(), 1, "one venue's row and no other");
}

/// **A leftover `venue-catalog-local.json` is ignored** (the owner's ruling of 2026-11-12: the lists
/// live in the settings database, with no import): a refresh records into the table, never reads or
/// rewrites the file, and does not crash over its contents.
#[test]
fn catalog_refresh_ignores_a_leftover_local_file() {
    let listing: Vec<Instrument> = (0..3).map(instrument).collect();
    let peer = catalog_peer(listing.clone());
    let (dir, env) = project(&peer.address_string());
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).expect("state dir");
    let leftover = state.join("venue-catalog-local.json");
    std::fs::write(&leftover, b"{ an old document, never read").expect("plant the leftover");

    let got = catalog_cli::run(&env, Some(dir.path()), &args(&["refresh", "alpaca"]));
    assert_eq!(format!("{got:?}"), format!("{:?}", ExitCode::SUCCESS));
    assert_eq!(recorded(dir.path())[0].instruments, listing, "recorded in the table");
    assert_eq!(
        std::fs::read(&leftover).expect("still there"),
        b"{ an old document, never read",
        "the file is neither read nor rewritten"
    );
}

/// **A gatewayhub that cannot be asked is exit 1, nothing fetched and nothing recorded** — not exit
/// 3, which would send the operator to store keys they may have stored.
#[test]
fn catalog_refresh_without_a_gatewayhub_is_exit_1_and_records_nothing() {
    let (dir, env) = project(&fake_peer::dead_address());
    let got = catalog_cli::run(&env, Some(dir.path()), &args(&["refresh", "alpaca"]));
    assert_eq!(format!("{got:?}"), exit(1));
    assert!(recorded(dir.path()).is_empty());
}

/// A presence the gatewayhub cannot give (`NotNeeded`: it serves no credential lane for the venue) is
/// exit 1 as well, and the fetch is not attempted.
#[test]
fn catalog_refresh_for_a_venue_the_gatewayhub_serves_no_lane_for_is_exit_1() {
    let peer = catalog_peer_with(vec![instrument(1)], CredentialPresence::NotNeeded);
    let (dir, env) = project(&peer.address_string());
    let got = catalog_cli::run(&env, Some(dir.path()), &args(&["refresh", "alpaca"]));
    assert_eq!(format!("{got:?}"), exit(1));
    assert!(!peer.requests().iter().any(|r| matches!(r, Request::FetchCredentialed { .. })));
}
