//! A policy `set_setting` against a real node: the old value it previews and the row it lands, from the stdio
//! server and from the desktop chat (`Server::in_process`), which dials with a device key.

use super::*;
use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey, Role};

/// The one policy ceiling [`a_policy_write_previews_the_nodes_old_value_and_lands_on_its_token`]
/// writes — a risk ceiling, the key class the deleted retype was demanded for.
const CEILING_KEY: &str = "policy.order_value_max";

/// What the node's settings DATABASE holds for the ceiling — the node's truth, read off the store
/// rather than off anything the tool answered.
fn stored_ceiling(dir: &std::path::Path) -> Option<String> {
    let source = vike_secrets::read_settings_in(dir).expect("read the node's settings database");
    let rows = &source.rows().expect("rows").settings;
    rows.iter()
        .find(|r| r.section == "policy" && r.key == "order_value_max")
        .map(|r| r.value.clone())
}

/// A node settings database holding the ceiling at 100.
fn seed_ceiling(dir: &std::path::Path) {
    vike_secrets::plant_settings_rows(
        dir,
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "policy".into(),
                key: "order_value_max".into(),
                value: "100".into(),
            }],
            venue: Vec::new(),
        },
    )
    .expect("seed the node's settings database");
}

/// **A policy `set_setting` against a REAL node: the preview shows the node's OWN old value, and
/// the preview token alone confirms it** (`docs/decisions/0086` point 7 — no `policy_confirm`, no
/// retype).
///
/// The pure tests beside [`Server::call_tool`] can only prove the `change` field's SHAPE — with no
/// node there is no old value to show. This is the half that proves the value is READ from the node
/// the write is aimed at, and that the preview → token → write path lands the row with nothing else
/// asked for. The old value the preview must show is read through the node's own `SettingsShow`, so
/// the assertion is about the line and not about how the node renders a float.
#[test]
fn a_policy_write_previews_the_nodes_old_value_and_lands_on_its_token() {
    let store = tempfile::tempdir().expect("tempdir");
    seed_ceiling(store.path());
    let (_mount, node) = spawn_hub_with_settings(store.path(), None);
    // The module doc's first measured fact: a paper core that has folded nothing never publishes,
    // and the preview and the confirm each read the node's frame for its account epoch.
    seed_order(node);
    let mut s = server_at(node);
    let old = vike_tradehub_client::settings_show(node, OBSERVE_KEY.as_bytes())
        .expect("the node serves its settings")
        .rows
        .into_iter()
        .find(|r| r.key == CEILING_KEY)
        .expect("the node carries the ceiling row")
        .value;

    let args = json!({ "key": CEILING_KEY, "value": "250" });
    let pv =
        s.call_tool("set_setting", &args).expect("a policy write PREVIEWS — nothing refuses it");
    assert_eq!(pv["will_execute"], json!(false), "{pv}");
    assert_eq!(
        pv["change"]["old"],
        json!(old),
        "the node's CURRENT value, read off the node: {pv}"
    );
    assert_eq!(pv["change"]["new"], json!("250"), "{pv}");
    assert_eq!(pv["change"]["line"], json!(format!("{CEILING_KEY}: {old} → 250")), "{pv}");
    assert_eq!(stored_ceiling(store.path()).as_deref(), Some("100"), "a preview writes nothing");

    let mut confirming = args.clone();
    confirming["confirm"] = json!(true);
    confirming["preview_token"] = pv["preview_token"].clone();
    let ok = s.call_tool("set_setting", &confirming).expect("the token alone confirms it");
    assert_eq!(ok["outcome"], "accepted", "{ok}");
    assert_eq!(ok["restart_required"], json!(true), "policy is never hot: {ok}");
    assert_eq!(
        stored_ceiling(store.path()).as_deref(),
        Some("250"),
        "the confirmed write lands in the node's settings database: {ok}"
    );
}

/// **The desktop chat reaches the node the desktop dials, by its caller's role** (the owner's ruling of 2026-12-10):
/// over this PC's device key an `admin`'s chat reads the node's frame, and its `set_setting` is ATTENDED, a preview
/// that writes nothing, then the row on its token; a `backtester`'s chat is refused both by role. With the desktop's
/// trading switch OFF the admin's chat still reads the node, is refused the write in the switch's words, and never
/// opens the node's write link.
#[test]
fn an_admin_chat_reads_and_writes_the_node_and_a_backtester_chat_is_refused() {
    let (device, _) = DeviceKey::generate().expect("a device key");
    let entry = AccessEntry {
        person: "owner".into(),
        device: "pc".into(),
        role: "admin".into(),
        public_key: device.public_key().to_vec(),
        revoked: false,
    };
    let id = device.key_id();
    let access = AccessList::new(move |key_id| (key_id == id).then(|| entry.clone()));
    let store = tempfile::tempdir().expect("tempdir");
    seed_ceiling(store.path());
    let (_mount, node) = spawn_hub_with_settings(store.path(), Some(access));
    // A paper core that has folded nothing never publishes (the module doc).
    seed_order(node);
    let session = |role, trading| {
        Server::in_process(
            "127.0.0.1:1".into(),
            "127.0.0.1:1".into(),
            Some(crate::InProcessNode { address: node.to_string(), trading }),
            Some(HubKeys::of_device(device.clone())),
            Some(role),
        )
    };
    let chat = |role| session(role, true);

    let mut switched_off = session(Role::Admin, false);
    let frame = switched_off.call_tool("node_snapshot", &json!({})).expect("reads stay");
    assert!(frame["sequence"].as_u64().unwrap_or_default() > 0, "the node's frame: {frame}");
    let write = json!({ "key": CEILING_KEY, "value": "250" });
    let refused = switched_off.call("set_setting", &write).expect_err("trading is switched off");
    assert!(refused.contains("trading is switched off in the desktop"), "{refused}");
    assert!(switched_off.control.is_none(), "no write link was opened");

    let mut admin = chat(Role::Admin);
    let frame =
        admin.call_tool("node_snapshot", &json!({})).expect("an admin's chat reads the node");
    assert!(frame["sequence"].as_u64().unwrap_or_default() > 0, "the node's frame: {frame}");
    let args = json!({ "key": CEILING_KEY, "value": "250" });
    let pv = admin.call_tool("set_setting", &args).expect("an attended chat PREVIEWS a setting");
    assert_eq!(pv["will_execute"], json!(false), "{pv}");
    assert_eq!(stored_ceiling(store.path()).as_deref(), Some("100"), "a preview writes nothing");
    let mut confirming = args.clone();
    confirming["confirm"] = json!(true);
    confirming["preview_token"] = pv["preview_token"].clone();
    let ok = admin.call_tool("set_setting", &confirming).expect("its token confirms it");
    assert_eq!(ok["outcome"], "accepted", "{ok}");
    assert_eq!(stored_ceiling(store.path()).as_deref(), Some("250"), "it lands: {ok}");

    let mut backtester = chat(Role::Backtester);
    for (tool, args) in [("node_snapshot", json!({})), ("set_setting", args)] {
        let refused = backtester.call(tool, &args).expect_err("withheld by role");
        assert!(refused.contains("the role `backtester`"), "{tool}: {refused}");
    }
}
