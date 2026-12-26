//! The start checks: no row is no door, loopback needs none of the three, and a public address refuses without TLS,
//! without a closed fence and without pass keys, each by its own refusal. Then what each session gets (the seven
//! locks' second and third, design 10.3 item 8) and the pass check following the settings store.

use std::time::Duration;

use super::*;
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::pass::{Pass, RefusalPass};
use vike_hub_protocol::plane::Plane;

use crate::refusals::RefusalAccesshubStartId;

/// A pass check that holds a key (row 10.3's shape), so the last public check passes.
struct Keyed;

impl PassCheck for Keyed {
    fn has_keys(&self) -> bool {
        true
    }

    fn caller(&self, _authorization: Option<&str>, _path: &str) -> Option<Caller> {
        None
    }

    fn ws_pass(&self, _pass: &str) -> Result<Pass, RefusalPass> {
        Err(RefusalPass::Signature)
    }
}

/// The production check over a store with no key row: it holds no key.
fn keyless() -> LiveJudge {
    LiveJudge::new(Box::new(|| false), Box::new(|| judge_of(&Settings::default())))
}

/// Settings with the address row `addr` and, when `tls` names a folder, a self-signed certificate's one PEM file there
/// (the chain, then its key).
fn settings(addr: Option<&str>, tls: Option<&Path>) -> Settings {
    let mut settings = Settings::default();
    settings.config.accesshub_addr = addr.map(str::to_string);
    if let Some(dir) = tls {
        let cert = vike_transport::test_support::self_signed("door");
        let pem = dir.join("door.pem");
        std::fs::write(&pem, format!("{}{}", cert.cert_pem, cert.key_pem)).expect("the PEM file");
        settings.config.accesshub_tls_cert = Some(pem);
    }
    settings
}

fn closed() -> FenceState {
    FenceState::Closed("Accesshub: writes …".to_string())
}

fn refusal(settings: &Settings, fence: &FenceState, pass: &dyn PassCheck) -> RefusalAccesshubStart {
    match plan(settings, fence, pass) {
        Err(refusal) => refusal,
        Ok(_) => panic!("the start was expected to refuse"),
    }
}

#[test]
fn no_address_row_is_no_door() {
    assert!(matches!(plan(&settings(None, None), &closed(), &Keyed), Ok(None)));
}

#[test]
fn loopback_opens_without_tls_fence_or_pass_keys() {
    let off = FenceState::Off("would apply …".to_string());
    let plan = plan(&settings(Some("127.0.0.1:0"), None), &off, &keyless())
        .expect("no refusal")
        .expect("a door");
    assert!(plan.tls.is_none(), "plain HTTP on loopback");
    assert_eq!(plan.addresses, vec!["127.0.0.1:0".parse::<SocketAddr>().expect("an address")]);
}

#[test]
fn a_public_address_refuses_without_tls_then_without_a_closed_fence_then_without_pass_keys() {
    let public = "0.0.0.0:0";
    let addr = public.to_string();
    let bare = settings(Some(public), None);
    assert_eq!(
        refusal(&bare, &closed(), &Keyed),
        RefusalAccesshubStart::PublicWithoutTls { addr: addr.clone() }
    );
    let dir = tempfile::tempdir().expect("a folder");
    let with_tls = settings(Some(public), Some(dir.path()));
    for fence in [
        FenceState::Off("would apply …".to_string()),
        FenceState::Absent("not Linux".to_string()),
        FenceState::NotDeclared("a test"),
    ] {
        let refused = refusal(&with_tls, &fence, &Keyed);
        assert_eq!(
            refused,
            RefusalAccesshubStart::PublicWithoutFence { addr: addr.clone() },
            "{fence:?}"
        );
    }
    let refused = refusal(&with_tls, &closed(), &keyless());
    assert_eq!(refused, RefusalAccesshubStart::PublicWithoutPassKeys { addr });
    assert_eq!(refused.id(), RefusalAccesshubStartId::PublicWithoutPassKeys);
    let plan = plan(&with_tls, &closed(), &Keyed).expect("all three held").expect("a door");
    assert!(plan.tls.is_some());
}

#[test]
fn a_half_set_or_unreadable_tls_row_and_an_unresolvable_address_refuse() {
    let mut ca_alone = settings(Some("127.0.0.1:0"), None);
    ca_alone.config.accesshub_tls_client_ca = Some(PathBuf::from("ca.crt"));
    assert_eq!(refusal(&ca_alone, &closed(), &Keyed), RefusalAccesshubStart::TlsIncomplete);
    // A PEM file with the chain and no key: the key is read out of the same file, and is not there.
    let dir = tempfile::tempdir().expect("a folder");
    let chain_only = dir.path().join("chain.pem");
    let cert = vike_transport::test_support::self_signed("door");
    std::fs::write(&chain_only, &cert.cert_pem).expect("the chain");
    let mut keyless = settings(Some("127.0.0.1:0"), None);
    keyless.config.accesshub_tls_cert = Some(chain_only.clone());
    let RefusalAccesshubStart::Tls { why } = refusal(&keyless, &closed(), &Keyed) else {
        panic!("a TLS refusal");
    };
    assert!(why.contains(&chain_only.display().to_string()), "it names the file: {why}");
    let bad_port = settings(Some("127.0.0.1:99999"), None);
    let refused = refusal(&bad_port, &closed(), &Keyed);
    assert_eq!(
        refused,
        RefusalAccesshubStart::Unresolvable { addr: "127.0.0.1:99999".to_string() }
    );
}

/// The trading tools no session of the door may list: every order verb, the mounts, the trading state, the settings
/// write and the series deletion.
const TRADING_TOOLS: [&str; 13] = [
    "submit_order",
    "submit_order_list",
    "submit_combo",
    "modify_order",
    "cancel_order",
    "mass_cancel",
    "close_all",
    "flatten",
    "mount_strategy",
    "unmount_strategy",
    "set_trading_state",
    "set_setting",
    "delete_series",
];

/// **Lock 2: no branch of the door reads a role.** Every caller's session, whatever user and tariff its pass names, is
/// the same `user` ring of research tools at `backtester`, and no trading tool is among them.
#[test]
fn every_callers_session_lists_the_same_research_tools_and_no_trading_tool() {
    let keys = HubKeys::new(Vec::new(), Vec::new());
    let open = session_server(
        "127.0.0.1:1".into(),
        "127.0.0.1:1".into(),
        keys,
        Arc::new(DialSlots::new(1)),
    );
    let names = |sub: &str, tariff: Option<&str>| -> Vec<String> {
        let caller = Caller { sub: sub.to_string(), tariff: tariff.map(str::to_string) };
        let tools = open(&caller).tools();
        tools.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()
    };
    let user = names("u42", Some("pro"));
    assert_eq!(user, names("u43", None), "a pass decides no tool");
    assert!(user.iter().any(|n| n == "run_backtest"), "{user:?}");
    for trading in TRADING_TOOLS {
        assert!(!user.iter().any(|n| n == trading), "{trading} is listed: {user:?}");
    }
}

/// A session's keys name its pass's user and tariff in every handshake and hold one of the process's dial slots,
/// within that user's share: of three datahub slots, one.
#[test]
fn a_sessions_keys_act_for_its_pass_and_share_the_dial_slots() {
    let slots = Arc::new(DialSlots::new(3).waiting_at_most(Duration::from_millis(50)));
    let caller = Caller { sub: "u42".to_string(), tariff: Some("pro".to_string()) };
    let keys = session_keys(&HubKeys::new(Vec::new(), Vec::new()), &slots, &caller);
    assert_eq!(keys.acts_for(), Some(("u42", Some("pro"))));
    let dial = keys.dial_slots().expect("the keys carry slots");
    let held = dial.take(Plane::Data).expect("a slot");
    assert_eq!(slots.held(Plane::Data), 1, "the process's slots");
    let share = dial.take(Plane::Data).expect_err("u42's share of three is one");
    let HubCallError::NotNow { id, .. } = &share else { panic!("{share:?}") };
    assert_eq!(id.as_deref(), Some("accesshub.hub.user_share"));
    drop(held);
}

/// **Lock 3: the door signs as `server/accesshub` alone.** The boot reads that one device key by name (never the
/// box's own) and no hub key.
#[test]
fn the_boot_reads_the_doors_own_device_key_by_name_and_no_hub_key() {
    let keys = own_keys();
    assert!(
        matches!(
            keys.device,
            vike_boot::DeviceKeyRead::Named { person: "server", device: "accesshub" }
        ),
        "{keys:?}"
    );
    assert!(matches!(keys.hub, vike_boot::HubKeyRead::None(_)), "{keys:?}");
}

/// **The pass check follows the settings store**: a site pass whose key is on `config.accesshub_pass_issuers` is
/// admitted; once the row is written without it, the next check refuses it, with no restart.
#[test]
fn the_pass_check_follows_the_store_and_refuses_a_revoked_key_at_the_next_request() {
    let dir = tempfile::tempdir().expect("a settings folder");
    let url = "https://door.example";
    let site = e2e::SiteKey::new("site-1", 7);
    let (pass, key) = (site.pass("u42", None), site.entry());
    let rows = |issuers: Option<String>| {
        let row = |key: &str, value: String| vike_secrets::SettingRow {
            section: "config".to_string(),
            key: key.to_string(),
            value,
        };
        let issuers = issuers.map(|entry| row("accesshub_pass_issuers", format!("\"{entry}\"")));
        let url = row("accesshub_public_url", format!("\"{url}\""));
        vike_secrets::StoredSettings {
            settings: issuers.into_iter().chain([url]).collect(),
            ..Default::default()
        }
    };
    vike_secrets::plant_settings_rows(dir.path(), &rows(Some(key.entry()))).expect("the rows");
    let judge = live_judge(Some(dir.path().to_path_buf()));
    let bearer = format!("Bearer {pass}");
    assert!(judge.has_keys());
    let caller = judge.caller(Some(&bearer), "/mcp").expect("admitted");
    assert_eq!(caller.acting_for(), ("u42", None));
    let in_address = format!("/mcp/{pass}");
    assert_eq!(judge.caller(None, &in_address), None, "a site pass never rides in the address");

    vike_secrets::plant_settings_rows(dir.path(), &rows(None)).expect("the key taken out");
    assert_eq!(judge.caller(Some(&bearer), "/mcp"), None, "refused from the next check");
    assert!(!judge.has_keys());
}

/// The door end to end over loopback, through this module's pass check and session builder and real hubs: a child
/// here, so it reaches `live_judge`.
#[cfg(test)]
#[path = "e2e_tests.rs"]
mod e2e;
