//! The command line, the boot's bind guard, the run order and the wire hook, with NO venue client
//! anywhere.
//!
//! The in-process tests drive [`run_with`] over a throwaway project directory named by
//! `VIKE_SETTINGS_DIR` in the `vars` map they hand it (the daemon reads no process environment), with
//! a recording closure as the wire, or with the REAL server (`wire::serve_ready`) over a minimal local
//! double of the two lanes, which is the seam the real `DataLaneBridge`/`VenueRest` are put through. The
//! shipped binary's own behaviour (status codes and streams) is
//! `crates/vike-gatewayhub/tests/server/help_cli.rs`'s.

use std::cell::Cell;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use vike_config::config::DEFAULT_GATEWAYHUB_ADDRESS;
use vike_data::source::SourceError;
use vike_data::{DataClient, DataClientSink};
use vike_gatewayhub_client::client::{GatewayClient, GatewayLink};
use vike_gatewayhub_client::proto::{
    FetchRows, FetchWhat, OptionsCall, OptionsFeedSpec, OptionsReply,
};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_model::CredentialPresence;
use vike_secrets::venue_setting::SettingTier;
use vike_secrets::{SettingRow, StoredSettings, VenueSettingRow};
use vike_venues::{BudgetClass, VenueRateLimitsMarket};

use super::args::read_args;
use super::boot::venue_settings_of;
use super::keys::{GatewayKeysRefusal, gateway_keys, pair_names};
use super::wire::{bind_ready, budget_counters, serve_ready};
use super::*;
use crate::budget::ceiling::BudgetCeilingAxis;
use crate::data::{DataLane, DataLaneHolder};
use crate::rest::{
    CatalogTraits, FeedOptionsHandle, FeedOptionsSink, FetchContext, RestLane, RestRosters,
};
use crate::server::bind::{BindRefusal, resolve_loopback};
use crate::server::lanes::ServerLanes;
use crate::session::ConnectionMemos;

/// `vars` naming `dir` as the project's settings directory, and nothing else.
fn vars_for(dir: &Path) -> HashMap<String, String> {
    HashMap::from([(
        "VIKE_SETTINGS_DIR".to_string(),
        dir.to_str().expect("a utf-8 temp path").to_string(),
    )])
}

/// A settings database holding `rows` (`section`, `key`, JSON scalar).
///
/// ⚠ No `venue_setting` rows are planted: that table has its own writer, which
/// `crates/vike-ops/tests/settings_secrets/credential_writer_gate.rs` pins to a short list of callers,
/// and a test of this daemon is not one of them. The venue-settings hand-over is tested on the
/// values themselves (`the_venue_settings_read_is_handed_on_whole`).
fn planted(rows: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("a temp settings dir");
    let settings = rows
        .iter()
        .map(|(section, key, value)| SettingRow {
            section: (*section).to_string(),
            key: (*key).to_string(),
            value: (*value).to_string(),
        })
        .collect();
    vike_secrets::plant_settings_rows(
        dir.path(),
        &StoredSettings { settings, ..Default::default() },
    )
    .expect("plant the rows");
    dir
}

/// An exit status as text: `ExitCode` is not comparable, and its `Debug` carries the number.
fn code(c: ExitCode) -> String {
    format!("{c:?}")
}

// -- the command line ---------------------------------------------------------------------------

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_string()).collect()
}

// -- the hub keys ------------------------------------------------------------------------------

/// The handle the boot would hand this root for a settings directory `dir` (the full scope).
fn store_at(dir: &Path) -> vike_secrets::CredentialStore {
    vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(dir)),
        vike_secrets::CredentialScope::Full,
    )
}

/// `(name, value)` rows written into the `hub_key` table of the store [`planted`] made, with the
/// writer's record-less `test-support` body. Every value is a fake literal of the test.
fn plant_hub_keys(dir: &Path, rows: &[(&str, &str)]) {
    let updates: Vec<(String, String)> =
        rows.iter().map(|(name, value)| ((*name).to_string(), (*value).to_string())).collect();
    vike_secrets::save_credentials_to_store_unjournalled(
        dir,
        vike_secrets::StoreTable::HubKey,
        &updates,
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .expect("plant the hub keys");
}

/// The value of every key another service owns, or a retired person key an old store may hold
/// (the tradehub's pair and admin key, the datahub's pair; decision 0288).
const OTHER_SERVICES_VALUE: &str = "a-key-of-another-service";
/// The gatewayhub's observe key, as these tests plant it.
const GATEWAY_OBSERVE_VALUE: &str = "gatewayhub-observe-key-of-this-test";
/// The gatewayhub's control key, as these tests plant it.
const GATEWAY_CONTROL_VALUE: &str = "gatewayhub-control-key-of-this-test";

/// The six names that are NOT this daemon's: `PLATFORM_KEYS` before the gatewayhub's four (the retired
/// person keys, decision 0288) and the datahub's strategy-lane key at `[9]`.
fn other_services_keys() -> Vec<(&'static str, &'static str)> {
    let table = vike_venues::credential_keys::PLATFORM_KEYS;
    table[..5].iter().chain(&table[9..]).map(|name| (*name, OTHER_SERVICES_VALUE)).collect()
}

/// **No key of the daemon's own in the store is a refusal, whatever else the store holds** - a box
/// that has not run `vike-trader gatewayhub setup`: no settings directory at all, a directory without a
/// database, a database without hub keys, and a database that holds EVERY OTHER service's keys (the
/// daemon must refuse rather than borrow the datahub's pair or the tradehub's). The words name both
/// key names and the remedy, and carry no value.
#[test]
fn gateway_keys_refuse_when_the_store_holds_no_gatewayhub_key() {
    let [observe, control] = pair_names();
    let no_database = tempfile::TempDir::new().expect("a temp dir");
    let empty = planted(&[]);
    let others = planted(&[]);
    plant_hub_keys(others.path(), &other_services_keys());

    let cases = [
        (
            "no location",
            vike_secrets::CredentialStore::open(None, vike_secrets::CredentialScope::Full),
        ),
        ("a directory without a database", store_at(no_database.path())),
        ("a database without hub keys", store_at(empty.path())),
        ("a database with only other services' keys", store_at(others.path())),
    ];
    for (what, store) in &cases {
        let refused = gateway_keys(store).expect_err(what);
        assert_eq!(refused, GatewayKeysRefusal::NotProvisioned { observe, control }, "{what}");
        let refused = refused.to_string();
        assert!(refused.contains("vike-trader gatewayhub setup"), "{what}: {refused}");
        assert!(!refused.contains(OTHER_SERVICES_VALUE), "{what}: a value in the refusal");
    }
}

/// **The pair the store holds is the pair the daemon verifies with**: the observe key signs the
/// `Read` scope, the control key the `Write` scope, and the `Account` scope stays without a key (that
/// refusal is structural, as the datahub's is). The store also holds every other service's keys,
/// each under its own value, and none of them is the daemon's.
#[test]
fn gateway_keys_hold_the_pair_the_store_holds() {
    let [observe, control] = pair_names();
    let dir = planted(&[]);
    let mut rows = other_services_keys();
    rows.push((observe, GATEWAY_OBSERVE_VALUE));
    rows.push((control, GATEWAY_CONTROL_VALUE));
    plant_hub_keys(dir.path(), &rows);

    let keys = gateway_keys(&store_at(dir.path())).expect("the pair is provisioned");
    assert!(keys.has(Scope::Read) && keys.has(Scope::Write), "{keys:?}");
    assert!(!keys.has(Scope::Account), "this daemon grants no Account scope: {keys:?}");
    assert_eq!(keys.key_for(Scope::Read), GATEWAY_OBSERVE_VALUE.as_bytes());
    assert_eq!(keys.key_for(Scope::Write), GATEWAY_CONTROL_VALUE.as_bytes());
    assert_ne!(keys.key_for(Scope::Read), OTHER_SERVICES_VALUE.as_bytes());
}

/// **The daemon's family read admits the Trade and Admin keys, and the Trade key ARMS its scope (W9b).**
/// Filing `[7]`/`[8]` under the gatewayhub widens the daemon's one read to four names; the keys it builds
/// are the pair's `Read` and `Write` and, because the store holds it, the `Trade` key: that scope is
/// served once the lane is mounted. The admin key is named and minted by nothing, so the `Account` scope
/// stays without a key and is refused at the handshake.
#[test]
fn the_trade_key_arms_its_scope_and_the_admin_key_arms_nothing() {
    let [observe, control] = pair_names();
    let table = vike_venues::credential_keys::PLATFORM_KEYS;
    let dir = planted(&[]);
    let mut rows = other_services_keys();
    rows.push((observe, GATEWAY_OBSERVE_VALUE));
    rows.push((control, GATEWAY_CONTROL_VALUE));
    rows.push((table[7], "the-trade-key-of-this-test"));
    rows.push((table[8], "the-admin-key-of-this-test"));
    plant_hub_keys(dir.path(), &rows);

    let keys = gateway_keys(&store_at(dir.path())).expect("the pair is provisioned");
    assert!(keys.has(Scope::Read) && keys.has(Scope::Write), "{keys:?}");
    assert!(
        keys.has(Scope::Trade),
        "the store holds the trade key, so it arms its scope: {keys:?}"
    );
    assert_eq!(keys.key_for(Scope::Trade), b"the-trade-key-of-this-test");
    assert!(!keys.has(Scope::Account), "{keys:?}");
    assert!(!crate::server::handshake::scope_is_served(Scope::Trade, false));
    assert!(!crate::server::handshake::scope_is_served(Scope::Account, false));
    assert!(!crate::server::handshake::scope_is_served(Scope::Account, true));
    assert!(crate::server::handshake::scope_is_served(Scope::Trade, true));
    // The family read DID hold them: the map the daemon read is the four names and no other.
    let held =
        store_at(dir.path()).hub_keys(vike_venues::credential_keys::is_gatewayhub_daemon_key);
    let held = held.expect("readable").secrets.into_map();
    let mut names: Vec<&str> = held.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut want = vec![observe, control, table[7], table[8]];
    want.sort_unstable();
    assert_eq!(names, want);
}

/// One key is enough to start: the scope without a key is then refused at the handshake (the ready
/// line shows which key is `absent`). NEITHER is the refusal above.
#[test]
fn a_single_key_is_enough_to_start() {
    let [observe, control] = pair_names();
    let only_observe = planted(&[]);
    plant_hub_keys(only_observe.path(), &[(observe, GATEWAY_OBSERVE_VALUE)]);
    let keys = gateway_keys(&store_at(only_observe.path())).expect("one key is a pair of one");
    assert!(keys.has(Scope::Read) && !keys.has(Scope::Write), "{keys:?}");

    let only_control = planted(&[]);
    plant_hub_keys(only_control.path(), &[(control, GATEWAY_CONTROL_VALUE)]);
    let keys = gateway_keys(&store_at(only_control.path())).expect("one key is a pair of one");
    assert!(!keys.has(Scope::Read) && keys.has(Scope::Write), "{keys:?}");
}

/// **A store that EXISTS and will not read is an ERROR, never "no keys configured".** Bytes that are
/// not a database where the database belongs (`chmod 000` proves nothing as root, which CI is): the
/// refusal is the UNREADABLE one, not the not-provisioned one (the remedies differ), the cause is
/// logged once at `error`, and no value reaches the log.
#[test]
fn an_unreadable_hub_key_store_is_an_error_and_not_an_absent_one() {
    let dir = tempfile::TempDir::new().expect("a temp dir");
    std::fs::create_dir_all(dir.path().join("db")).expect("the db directory");
    std::fs::write(vike_secrets::db_path_in(dir.path()), b"not a sqlite database at all")
        .expect("plant the garbage");

    let (refused, events) = vike_log::capture::captured(|| gateway_keys(&store_at(dir.path())));
    let refused = refused.expect_err("an unreadable store gives no keys");
    assert_eq!(refused, GatewayKeysRefusal::StoreUnreadable, "not the unconfigured answer");
    let errors: Vec<&str> = events
        .iter()
        .filter(|e| e.level == tracing::Level::ERROR)
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(errors.len(), 1, "the unreadable store is logged, once: {events:?}");
    assert!(errors[0].contains("NOT the same as no keys being provisioned"), "{}", errors[0]);
}

/// ⚠ The pair is read out of `PLATFORM_KEYS` by INDEX, so this is the assertion that the indexing is
/// right: both names are the gatewayhub's, observe first and control second, and the daemon's family
/// predicate admits them (a reorder of the table makes the family read return no key and the daemon
/// refuse to start, rather than serve under another service's name).
#[test]
fn the_pair_names_are_the_gatewayhubs_and_classified_as_such() {
    let [observe, control] = pair_names();
    assert!(observe.contains("GATEWAYHUB") && observe.contains("OBSERVE"), "{observe}");
    assert!(control.contains("GATEWAYHUB") && control.contains("CONTROL"), "{control}");
    for name in [observe, control] {
        assert_eq!(
            vike_venues::credential_keys::platform_key_service(name),
            Some(vike_venues::credential_keys::GATEWAYHUB_SERVICE)
        );
        assert!(vike_venues::credential_keys::is_gatewayhub_daemon_key(name), "{name}");
    }
}

// -- the trade lane's deployment map and its refreshed snapshot (W9c) -----------------------------

/// The venue half's settings, read from a REAL planted store: the deployment names the bridges look up
/// (a finding of the independent W2 review: the gatewayhub's map started empty and held five flags, so
/// every broker/builder code, builder fee, JForex tool path and the geoblock override the operator filed
/// stopped reaching the bridges), and the re-read each tradehub-driven step performs (the directory, the
/// venue settings and the flags were taken once at the daemon's start).
#[cfg(all(feature = "data", feature = "trade"))]
mod trade_store {
    use std::collections::{BTreeSet, HashMap};

    use vike_model::AccountTier;
    use vike_secrets::{CredentialScope, CredentialStore, StoreLocation};

    use super::super::vars::{deployment_names, deployment_vars, trade_source};
    use super::*;
    use crate::registry::trade::REGISTRY;
    use crate::trade::adapters::contract::adapter_flags;
    use crate::trade::adapters::refreshed::RefreshedTrade;
    use crate::trade::lane::TradeLane;
    use vike_bridge_core::venue_adapter::AdapterFlags;

    /// A planted account's credential: distinctive, so "the value did not travel" can actually fail.
    const ACCOUNT_SECRET: &str = "fake-account-api-key-7q7q-never-in-the-map";

    fn store_over(dir: &Path, scope: CredentialScope) -> CredentialStore {
        CredentialStore::open(Some(StoreLocation::new(dir)), scope)
    }

    fn file_deployment(dir: &Path, rows: &[(String, String)]) {
        vike_secrets::save_credentials_to_store_unjournalled(
            dir,
            vike_secrets::StoreTable::Credential,
            rows,
            vike_secrets::CredentialUpsertIntent::Add,
        )
        .expect("file the deployment rows");
    }

    fn replace_deployment(dir: &Path, name: &str, value: &str) {
        vike_secrets::save_credentials_to_store_unjournalled(
            dir,
            vike_secrets::StoreTable::Credential,
            &[(name.to_string(), value.to_string())],
            vike_secrets::CredentialUpsertIntent::Replace,
        )
        .expect("replace the deployment row");
    }

    /// An unlabelled row of `venue` at `tier`, stating the venue's fixture symbol (an account that states none
    /// does not run: decision 0156, amended 2026-11-13).
    fn create_account(dir: &Path, venue: &str, tier: AccountTier) -> i64 {
        let id = vike_secrets::edit_account_in_unjournalled(
            dir,
            vike_secrets::AccountEdit::Create { venue, tier, label: None },
        )
        .expect("create the account")
        .after
        .expect("a create returns its row")
        .id;
        if let Some(symbol) = vike_secrets::fixture_account_symbol(venue) {
            vike_secrets::edit_account_in_unjournalled(
                dir,
                vike_secrets::AccountEdit::SetSymbol { id, symbol: Some(symbol) },
            )
            .expect("state the account's symbol");
        }
        id
    }

    fn file_account_fields(dir: &Path, id: i64, fields: &[(&str, &str)]) {
        let fields: Vec<(String, String)> =
            fields.iter().map(|(f, v)| ((*f).to_string(), (*v).to_string())).collect();
        vike_secrets::save_owned_credentials_unjournalled(
            dir,
            &vike_secrets::CredentialOwner::Account(id),
            &fields,
            vike_secrets::CredentialUpsertIntent::Add,
        )
        .expect("file the account's fields");
    }

    /// BEFORE: the tradehub's map — `workspace_credentials()` (the store's whole by-name map,
    /// `read_all`), kept here as the reference implementation the new map is held to. (The tradehub wrote
    /// its flags over it as strings; the flags ride `TradeLaneSnapshot::flags` now, so no flag name is in
    /// either half of the comparison.)
    fn the_tradehubs_map(store: &CredentialStore) -> HashMap<String, String> {
        store.read_all().expect("the store reads").secrets.into_map()
    }

    /// The names a bridge can look up: the deployment names.
    fn bridge_readable() -> BTreeSet<String> {
        deployment_names().into_iter().collect()
    }

    /// One store holding every deployment name, rows of other readers, a store row spelled like a flag,
    /// and an account with a key; the tradehub's map and the gatewayhub's agree on EVERY name a bridge
    /// can read, VALUES included, the new one holds nothing else, and the account's key is not in it.
    fn assert_the_maps_agree(scope: CredentialScope) {
        let dir = planted(&[]);
        let path = dir.path();
        // Every name a bridge looks up, each with its own distinctive value.
        let mut rows: Vec<(String, String)> =
            deployment_names().into_iter().map(|n| (n.clone(), format!("value-of-{n}"))).collect();
        // Rows of OTHER readers (the pager token, a data provider's key): in the tradehub's map, read by
        // nothing in the venue half.
        let others: Vec<String> = vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID
            .iter()
            .filter(|(_, reader, _)| !reader.starts_with("bridges/"))
            .map(|(name, ..)| (*name).to_string())
            .collect();
        rows.extend(others.iter().map(|n| (n.clone(), format!("other-reader-{n}"))));
        // A store row spelled like a FLAG's retired name: the flag row is the sole source, so nothing reads it.
        rows.push((vike_config::flags::POLY_EXEC_ENV.to_string(), "1".to_string()));
        file_deployment(path, &rows);
        let id = create_account(path, "binance", AccountTier::Demo);
        file_account_fields(
            path,
            id,
            &[("API_KEY", ACCOUNT_SECRET), ("API_SECRET", ACCOUNT_SECRET)],
        );

        let store = store_over(path, scope);
        let old = the_tradehubs_map(&store);
        let new = deployment_vars(&store);

        // Preconditions: the comparison is not vacuous.
        assert!(
            old.values().any(|v| v == ACCOUNT_SECRET),
            "the tradehub's map held every credential row, an account's key included"
        );
        let readable = bridge_readable();
        let present_in_old = readable.iter().filter(|n| old.contains_key(*n)).count();
        assert!(present_in_old >= readable.len() / 2, "the store holds the deployment rows");

        for name in &readable {
            assert_eq!(
                new.get(name),
                old.get(name),
                "{name}: the gatewayhub's map differs from the tradehub's"
            );
        }
        let held: BTreeSet<&String> = new.keys().collect();
        let allowed: BTreeSet<&String> = readable.iter().collect();
        assert!(held.is_subset(&allowed), "nothing beyond the readable names: {held:?}");
        assert!(
            new.values().all(|v| v != ACCOUNT_SECRET),
            "an account's credential value never rides in the deployment map"
        );
        for other in &others {
            assert!(!new.contains_key(other), "{other} is no business of the venue half");
        }
        assert!(
            !new.contains_key(vike_config::flags::POLY_EXEC_ENV),
            "a store row cannot arm a flag: it is no deployment name, so nothing reads it"
        );
    }

    #[test]
    fn the_deployment_map_is_the_tradehubs_for_every_name_a_bridge_reads() {
        assert_the_maps_agree(CredentialScope::Full);
    }

    /// Under the demo scope the aster and polymarket families are withheld from BOTH reads alike.
    #[test]
    fn the_deployment_map_is_the_tradehubs_under_the_demo_scope_too() {
        assert_the_maps_agree(CredentialScope::NoLiveKeys);
    }

    /// Spot check by value, so the property above cannot hold by both maps being empty: one attribution
    /// code and a JForex path reach the map, and the code is the one a bridge parses out of it.
    #[test]
    fn a_filed_attribution_code_and_a_filed_tool_path_reach_the_map() {
        let dir = planted(&[]);
        let attribution = vike_venues::credential_keys::attribution_var_for("okx")
            .expect("okx carries a broker code");
        let tool = vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID
            .iter()
            .find(|(_, reader, _)| *reader == "bridges/dukascopy")
            .map(|(name, ..)| (*name).to_string())
            .expect("dukascopy reads a deployment name");
        file_deployment(
            dir.path(),
            &[
                (attribution.clone(), "BROKER-1".to_string()),
                (tool.clone(), "/opt/tool".to_string()),
            ],
        );
        let store = store_over(dir.path(), CredentialScope::Full);
        let vars = deployment_vars(&store);
        assert_eq!(vars[&attribution], "BROKER-1");
        assert_eq!(vars[&tool], "/opt/tool");
        assert_eq!(
            vike_secrets::credentials::attribution_code_from(&vars, "okx").as_deref(),
            Some("BROKER-1")
        );
    }

    fn row_of(
        table: &vike_gatewayhub_client::proto::ArmingTableWire,
        venue: &str,
    ) -> vike_gatewayhub_client::proto::ArmingRowWire {
        table
            .rows
            .iter()
            .find(|r| r.venue.word() == venue && r.label.is_default())
            .unwrap_or_else(|| panic!("a default {venue} row in {:?}", table.rows))
            .clone()
    }

    /// **A tradehub restart picks up an edit**: the lane built once, then the store edited between steps:
    /// a key added, a tier changed, a deployment name rotated, a `venue_setting` changed, a flag set.
    #[test]
    fn a_tradehub_restart_picks_up_edits_made_since_the_daemon_started() {
        let dir = planted(&[]);
        let path = dir.path();
        let id = create_account(path, "binance", AccountTier::Demo);
        let rotated = vike_venues::credential_keys::attribution_var_for("okx").expect("a code");
        file_deployment(path, &[(rotated.clone(), "CODE-ONE".to_string())]);
        let lane = RefreshedTrade::new(
            REGISTRY,
            trade_source(
                store_over(path, CredentialScope::Full),
                Some(path.to_path_buf()),
                vike_config::Flags::default(),
            ),
        );
        assert_eq!(
            lane.account_tier(vike_execution::testing::account_key("binance")),
            Ok(AccountTier::Demo)
        );
        assert!(row_of(&lane.arming_table(), "binance").effective.is_none(), "no key yet");
        assert_eq!(lane.current_vars()[&rotated], "CODE-ONE");
        assert!(!lane.current_flags().poly_exec);

        // A key is filed: the next table arms the account.
        file_account_fields(
            path,
            id,
            &[("API_KEY", ACCOUNT_SECRET), ("API_SECRET", ACCOUNT_SECRET)],
        );
        assert_eq!(
            row_of(&lane.arming_table(), "binance").effective,
            Some(AccountTier::Demo),
            "a credential filed after the daemon started is read"
        );

        // A tier edit.
        vike_secrets::edit_account_in_unjournalled(
            path,
            vike_secrets::AccountEdit::SetTier { id, tier: AccountTier::Live },
        )
        .expect("set the tier");
        assert_eq!(
            lane.account_tier(vike_execution::testing::account_key("binance")),
            Ok(AccountTier::Live)
        );

        // The deployment name rotated, the venue's settings changed and a flag set — the flag through the
        // fixture's plant (it rewrites the settings tables, never the credentials), the venue row through its writer.
        replace_deployment(path, &rotated, "CODE-TWO");
        vike_secrets::plant_settings_rows(
            path,
            &StoredSettings {
                settings: vec![SettingRow {
                    section: "flags".to_string(),
                    key: "poly_exec".to_string(),
                    value: "true".to_string(),
                }],
                venue: Vec::new(),
            },
        )
        .expect("plant the flag");
        vike_secrets::set_venue_setting_in_unjournalled(
            path,
            "bybit",
            None,
            &vike_venues::venue_fields::MARK_STREAMS,
            "0",
        )
        .expect("write the venue setting");
        let _ = lane.arming_table();
        let vars = lane.current_vars();
        assert_eq!(vars[&rotated], "CODE-TWO", "a rotated deployment name is read");
        assert!(lane.current_flags().poly_exec, "an edited flag is read");
        assert!(
            lane.current_venue_settings().get("bybit").is_some_and(|s| s
                .rows()
                .any(|(_, field, value)| *field == vike_venues::venue_fields::MARK_STREAMS
                    && value == "0")),
            "an edited venue_setting is read"
        );
    }

    /// Every flag a start reads, on: what the boot resolved in the tests below.
    fn every_adapter_flag_on() -> vike_config::Flags {
        vike_config::Flags {
            poly_exec: true,
            poly_reconcile: true,
            hyperliquid_hip3: true,
            allow_withdraw_keys: true,
            ..vike_config::Flags::default()
        }
    }

    /// The four gates a start is handed, every one ON.
    const ALL_ON: AdapterFlags = AdapterFlags {
        poly_exec: true,
        poly_reconcile: true,
        hyperliquid_hip3: true,
        allow_withdraw_keys: true,
    };

    fn all_flags(value: &str) -> Vec<(&'static str, &'static str, &str)> {
        ["poly_exec", "poly_reconcile", "hyperliquid_hip3", "allow_withdraw_keys"]
            .into_iter()
            .map(|key| ("flags", key, value))
            .collect()
    }

    /// **A flag read that cannot be trusted fails CLOSED (review 15, finding 1).** The operator turns every
    /// flag off in the same edit that leaves one illegal row anywhere in the settings: the loader marks the
    /// whole store, and a restart of an adapter must NOT re-arm on the flag values it held before the edit
    /// (`poly_exec` on is real-money Polymarket execution, `allow_withdraw_keys` on arms a withdraw-capable
    /// key). The BEFORE tree refused to boot on such a row; every start here lands on the guarded default.
    #[test]
    fn an_illegal_row_beside_a_switched_off_flag_fails_the_flags_closed() {
        let dir = planted(&all_flags("true"));
        let path = dir.path();
        let source = trade_source(
            store_over(path, CredentialScope::Full),
            Some(path.to_path_buf()),
            every_adapter_flag_on(),
        );
        let (_, snapshot) = source();
        assert_eq!(
            adapter_flags(&snapshot.flags),
            ALL_ON,
            "a clean read gives the rows' own values (the control)"
        );

        // The edit: every flag off, and one typo'd row of a different section left in the store.
        let mut rows = all_flags("false");
        rows.push(("policy", "max_levrage", "3.0"));
        vike_secrets::plant_settings_rows(
            path,
            &StoredSettings {
                settings: rows
                    .iter()
                    .map(|(section, key, value)| SettingRow {
                        section: (*section).to_string(),
                        key: (*key).to_string(),
                        value: (*value).to_string(),
                    })
                    .collect(),
                venue: Vec::new(),
            },
        )
        .expect("plant the edit");
        let (_, snapshot) = source();
        assert_eq!(
            adapter_flags(&snapshot.flags),
            AdapterFlags::default(),
            "an untrusted read must not keep the more permissive values it last held"
        );
    }

    /// The same for a store that will not OPEN: the flags fall to the guarded defaults, whatever the boot
    /// had resolved, and the next clean read gives the rows' values back.
    #[test]
    fn an_unreadable_settings_store_fails_the_flags_closed_and_recovers() {
        let dir = planted(&all_flags("true"));
        let path = dir.path();
        let source = trade_source(
            store_over(path, CredentialScope::Full),
            Some(path.to_path_buf()),
            every_adapter_flag_on(),
        );
        let db = vike_secrets::db_path_in(path);
        let good = std::fs::read(&db).expect("the planted database");
        std::fs::write(&db, b"not a sqlite database, and not empty either").expect("break it");
        let (_, snapshot) = source();
        assert_eq!(adapter_flags(&snapshot.flags), AdapterFlags::default());

        std::fs::write(&db, good).expect("restore it");
        let (_, snapshot) = source();
        assert_eq!(
            adapter_flags(&snapshot.flags),
            ALL_ON,
            "once the store reads again the rows are the answer"
        );
    }

    /// **A venue_setting table that cannot be read is CARRIED, not hidden (review 15, finding 6)**: the
    /// source's snapshot names the fault, and `TradeLaneBridge::start` refuses on it
    /// (`bridge_trade_tests.rs`'s `a_start_on_unread_venue_settings_is_refused_and_the_bridge_is_not_asked`),
    /// because the venue settings carry a gateway host and port (ibkr), the account-wide market list and the
    /// order-path opt-ins, none of which a built-in default can stand in for.
    #[test]
    fn an_unreadable_venue_setting_table_is_carried_in_the_snapshot_not_hidden() {
        // Either file of a split store (row 1.2): the rows' `settings.db`, and the `keys.db` a SECRET field's value
        // is read from.
        for broken in [vike_secrets::split_db_path_in, vike_secrets::keys_db_path_in] {
            let dir = planted(&[]);
            let path = dir.path();
            let source = trade_source(
                store_over(path, CredentialScope::Full),
                Some(path.to_path_buf()),
                vike_config::Flags::default(),
            );
            let (_, snapshot) = source();
            assert_eq!(snapshot.venue_settings_unread, None, "a readable table carries no fault");

            let db = broken(path);
            assert!(db.is_file(), "the premise: a store born split, {}", db.display());
            std::fs::write(&db, b"not a sqlite database, nor empty").expect("break the database");
            let (_, snapshot) = source();
            let why =
                snapshot.venue_settings_unread.expect("an unreadable table is carried, not hidden");
            assert!(why.contains(&db.display().to_string()), "the fault names the file: {why}");
        }
    }
}

#[cfg(test)]
#[path = "gatewayhub_cli_tests/command_line.rs"]
mod command_line;
#[cfg(test)]
#[path = "gatewayhub_cli_tests/serving.rs"]
mod serving;
