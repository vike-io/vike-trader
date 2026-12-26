use super::*;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, ArmingBlock, Venue};

/// The wire format, end to end: field ORDER, the absent-vs-empty distinction, and the file the
/// record lands in.
#[test]
fn a_settings_write_lands_as_one_json_line() {
    let r = root();
    let j = journal(r.path());
    let change = Change::set_setting(
        ChangeOutcome::AppliedPendingRestart,
        ChangeActor::wire(Some("127.0.0.1:51234"), Some("control"), None, None),
        "policy.toml",
        "policy.order_value_max",
        Some("100"),
        "250",
    )
    .with_reason(Some("raising ahead of the CPI print"));

    let path = j.append(T, &change).expect("append");
    assert_eq!(path.file_name().unwrap(), "changes-2026-08.jsonl");

    let raw = std::fs::read_to_string(&path).expect("read back");
    assert!(raw.ends_with('\n'), "every record is newline-terminated: {raw:?}");
    assert_eq!(raw.lines().count(), 1);

    // `kind` sits immediately after the timestamp and the sequence, so a reader can discard a
    // line on a short PREFIX rather than parsing it whole. This is the wire format, not a
    // formatting preference — asserted on the literal bytes, since a `serde_json::Value`
    // round-trip is order-blind and would pass whatever order the struct declares.
    assert!(raw.starts_with(r#"{"ts_ms":"#), "ts_ms leads the line: {raw}");
    let at = |k: &str| raw.find(k).unwrap_or_else(|| panic!("{k} in {raw}"));
    assert!(at(r#""seq""#) < at(r#""kind""#), "seq then kind: {raw}");
    assert!(at(r#""kind""#) < at(r#""outcome""#), "kind precedes outcome: {raw}");
    assert!(at(r#""kind""#) < at(r#""target""#), "…and the target it discriminates: {raw}");
    assert!(at(r#""kind""#) < 64, "kind is inside a short prefix: {raw}");

    let v = &read_lines(&path)[0];
    assert_eq!(v["kind"], KIND_SET_SETTING);
    assert_eq!(v["outcome"], "applied_pending_restart");
    assert_eq!(v["actor"]["origin"], "wire");
    assert_eq!(v["actor"]["peer"], "127.0.0.1:51234");
    assert_eq!(v["actor"]["scope"], "control");
    assert!(v["actor"].get("key_id").is_none(), "an absent key id records no field");
    assert_eq!(v["target"]["file"], "policy.toml");
    assert_eq!(v["target"]["key"], "policy.order_value_max");
    assert_eq!(v["target"]["old"], "100");
    assert_eq!(v["target"]["new"], "250");
    assert_eq!(v["reason"], "raising ahead of the CPI print");
    assert_eq!(v["proc"]["bin"], "vike-test");
    assert_eq!(v["proc"]["pid"], 4711);
    assert_eq!(v["ts_ms"], T);
}

/// ⚠ ABSENT is not empty. "The ceiling was unset" and "the ceiling was blank" must not read
/// identically — the distinction `vike_config::write::SettingsWrite` draws with
/// `old_value: Option<String>` and the one an incident review turns on.
#[test]
fn an_absent_old_value_is_an_absent_field_not_an_empty_one() {
    let r = root();
    let j = journal(r.path());

    let absent = Change::set_setting(
        ChangeOutcome::Applied,
        ChangeActor::Gui,
        "policy.toml",
        "policy.x",
        None,
        "1",
    );
    let empty = Change::set_setting(
        ChangeOutcome::Applied,
        ChangeActor::Gui,
        "policy.toml",
        "policy.x",
        Some(""),
        "1",
    );
    let path = j.append(T, &absent).expect("append");
    j.append(T, &empty).expect("append");

    let lines = read_lines(&path);
    assert!(lines[0]["target"].get("old").is_none(), "not in the file at all: no field");
    assert_eq!(lines[1]["target"]["old"], "", "in the file, holding nothing: an empty string");
    // …and the two really are different lines, so this cannot pass by both being absent.
    assert_ne!(lines[0]["target"], lines[1]["target"]);
}

/// A rationale that sanitizes to nothing records NO field, rather than a blank one that reads
/// like a supplied-but-empty explanation.
#[test]
fn an_empty_reason_records_no_field() {
    let r = root();
    let j = journal(r.path());
    for raw in [None, Some(""), Some("   "), Some("\n\t")] {
        let c = Change::set_setting(
            ChangeOutcome::Applied,
            ChangeActor::Gui,
            "f.toml",
            "f.k",
            None,
            "1",
        )
        .with_reason(raw);
        let line = j.render(T, &c).expect("render");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(v.get("reason").is_none(), "{raw:?} must record no reason: {line}");
    }
}

/// Every actor variant round-trips as `origin` plus what that channel actually knows. There is
/// no `user` field anywhere: a person is named only by the wire actor a device key authenticated.
#[test]
fn every_actor_records_its_channel_and_never_a_user() {
    let r = root();
    let j = journal(r.path());
    let cases = [
        (ChangeActor::wire(Some("<host>:9000"), Some("control"), Some("nk-3f21"), None), "wire"),
        (ChangeActor::Gui, "gui"),
        (ChangeActor::cli("vike-trader"), "cli"),
        (ChangeActor::venue("ctrader"), "venue"),
        (ChangeActor::Boot, "boot"),
    ];
    for (actor, origin) in cases {
        let c = Change::set_setting(ChangeOutcome::Applied, actor, "f.toml", "f.k", None, "1");
        let line = j.render(T, &c).expect("render");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["actor"]["origin"], origin, "{line}");
        assert!(v["actor"].get("user").is_none(), "no invented human actor: {line}");
    }
    // The wire actor's key id is an ID, and the record must carry it rather than the key.
    let c = Change::set_setting(
        ChangeOutcome::Applied,
        ChangeActor::wire(None, Some("control"), Some("nk-3f21"), None),
        "f.toml",
        "f.k",
        None,
        "1",
    );
    let line = j.render(T, &c).expect("render");
    assert!(line.contains("nk-3f21"), "{line}");
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert!(v["actor"].get("peer").is_none(), "an unknown peer records no field: {line}");
    assert!(v["actor"].get("person").is_none(), "a shared key names no person: {line}");
    assert!(v["actor"].get("device").is_none(), "…and no device: {line}");
}

/// **A wire command a device key sent names its person and device** (decision 0288 item 5), in the
/// record's own field order, and an access-list change is a kind of its own.
#[test]
fn a_device_wire_command_and_an_access_change_name_the_person() {
    let r = root();
    let j = journal(r.path());
    let alice = || {
        ChangeActor::wire(
            Some("127.0.0.1:50001"),
            Some("control"),
            Some("nk-5e440000000000aa"),
            Some(("alice", "macbook")),
        )
    };
    let submit = Change::wire_command(ChangeOutcome::Applied, alice(), "submit", "a3f10007", "")
        .with_reason(Some("flattening ahead of the print"));
    let flatten = Change::wire_command(ChangeOutcome::Applied, alice(), "flatten", "", "");
    let run = Change::wire_command(ChangeOutcome::Applied, alice(), "RunBacktest", "", "j-0007");
    let revoke = Change::access(
        ChangeOutcome::Applied,
        ChangeActor::cli("vike-trader"),
        "revoke",
        "alice",
        Some("macbook"),
        Some("control"),
        Some("nk-5e440000000000aa"),
    );
    let invite = Change::access(
        ChangeOutcome::Applied,
        ChangeActor::cli("vike-trader"),
        "invite",
        "bob",
        None,
        Some("observe"),
        None,
    );
    let path = j.append(T, &submit).expect("append");
    j.append(T, &flatten).expect("append");
    j.append(T, &revoke).expect("append");
    j.append(T, &invite).expect("append");
    j.append(T, &run).expect("append");

    let raw = std::fs::read_to_string(&path).expect("read back");
    assert!(
        raw.contains(
            r#""actor":{"origin":"wire","peer":"127.0.0.1:50001","scope":"control","key_id":"nk-5e440000000000aa","person":"alice","device":"macbook"}"#
        ),
        "{raw}"
    );
    let lines = read_lines(&path);
    assert_eq!(lines[0]["kind"], KIND_WIRE_COMMAND);
    assert_eq!(lines[0]["target"]["verb"], "submit");
    assert_eq!(lines[0]["target"]["order_client_id"], "a3f10007");
    assert_eq!(lines[0]["reason"], "flattening ahead of the print");
    assert!(
        lines[1]["target"].get("order_client_id").is_none(),
        "an account-wide verb names no order"
    );
    assert!(lines[0]["target"].get("run").is_none(), "an order names no run");
    assert_eq!(lines[4]["target"]["verb"], "RunBacktest");
    assert_eq!(lines[4]["target"]["run"], "j-0007");
    assert!(lines[4]["target"].get("order_client_id").is_none(), "a run names no order");
    assert_eq!(lines[2]["kind"], KIND_ACCESS);
    assert_eq!(lines[2]["actor"]["origin"], "cli");
    for (k, want) in [
        ("verb", "revoke"),
        ("person", "alice"),
        ("device", "macbook"),
        ("role", "control"),
        ("key_id", "nk-5e440000000000aa"),
    ] {
        assert_eq!(lines[2]["target"][k], want, "{k}");
    }
    assert_eq!(lines[3]["target"]["verb"], "invite");
    assert_eq!(lines[3]["target"]["role"], "observe");
    for absent in ["device", "key_id"] {
        assert!(lines[3]["target"].get(absent).is_none(), "an invitation names no {absent}");
    }
}

/// A credential record carries NAMES and a COUNT — and the count is the TRUE total, so a capped
/// record says how much it is not showing.
#[test]
fn a_credential_record_carries_names_and_a_true_count() {
    let r = root();
    let j = journal(r.path());
    let keys = ["OKX_LIVE_API_KEY", "OKX_LIVE_API_SECRET", "OKX_LIVE_API_PASSPHRASE"];
    let c = Change::credential_write(
        ChangeOutcome::Applied,
        ChangeActor::Gui,
        "secrets.env",
        "okx",
        ChangeCredentialTier::Account(AccountTier::Live),
        &keys,
    );
    let path = j.append(T, &c).expect("append");
    let v = &read_lines(&path)[0];
    assert_eq!(v["kind"], KIND_CREDENTIAL_WRITE);
    assert_eq!(v["target"]["venue"], "okx");
    assert_eq!(v["target"]["tier"], "live");
    assert_eq!(v["target"]["count"], 3);
    let recorded: Vec<&str> =
        v["target"]["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
    assert_eq!(recorded, keys, "the names are what makes the record answerable");

    // Over the cap: the names are trimmed, the COUNT is not — the record admits the trim.
    let many: Vec<String> = (0..40).map(|i| format!("V{i}_LIVE_API_KEY")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let c = Change::credential_write(
        ChangeOutcome::Applied,
        ChangeActor::Gui,
        "secrets.env",
        "multi",
        ChangeCredentialTier::Account(AccountTier::Live),
        &refs,
    );
    let ChangeTarget::Credential(t) = c.target() else { panic!("credential target") };
    assert_eq!(t.keys().len(), MAX_CREDENTIAL_KEYS, "names are capped");
    assert_eq!(t.count(), 40, "…and the count still tells the truth");
}

/// A key NAME cell is reduced to `[A-Za-z0-9_#.]`, so a caller that passed the wrong thing cannot
/// get other punctuation, whitespace, `=` or a line terminator into the record.
#[test]
fn a_credential_key_name_is_reduced_to_its_alphabet() {
    let r = root();
    let j = journal(r.path());
    let c = Change::credential_write(
        ChangeOutcome::Applied,
        ChangeActor::Gui,
        "secrets.env",
        "okx",
        ChangeCredentialTier::Account(AccountTier::Live),
        &["OKX_LIVE_API_KEY=sk-live-abc\nOKX_LIVE_API_SECRET"],
    );
    let line = j.render(T, &c).expect("render");
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    let got = v["target"]["keys"][0].as_str().unwrap();
    assert!(!got.contains('='), "no assignment survives: {got}");
    assert!(!got.contains('\n') && !got.contains('-'), "no separator survives: {got}");
    assert_eq!(got, "OKX_LIVE_API_KEYskliveabcOKX_LIVE_API_SECRET", "{got}");
}

/// **The store's own row names survive the reduction intact** — `{venue}#{id}.{FIELD}` for an
/// account's row and `{venue}.{FIELD}` for a venue's (decision 0156 item 6), the names a reader
/// searches the ledger for — while `=`, whitespace and every line terminator are still removed.
#[test]
fn the_stores_row_names_survive_and_nothing_else_is_admitted() {
    let r = root();
    let j = journal(r.path());
    let c = Change::credential_write(
        ChangeOutcome::Applied,
        ChangeActor::Gui,
        "vike.db",
        "binance",
        ChangeCredentialTier::Account(AccountTier::Live),
        &["binance#7.API_KEY", "ctrader.CLIENT_ID", "binance#7.API_SECRET= sk\tlive\r\nx"],
    );
    let line = j.render(T, &c).expect("render");
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    let keys: Vec<&str> =
        v["target"]["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
    assert_eq!(keys[0], "binance#7.API_KEY", "an account's row name is kept whole");
    assert_eq!(keys[1], "ctrader.CLIENT_ID", "a venue's row name is kept whole");
    assert_eq!(keys[2], "binance#7.API_SECRETsklivex", "= whitespace and terminators go: {line}");
}

/// The boot anchor: one record per process start carrying the effective ceilings, with `None`
/// distinguishable from a value.
#[test]
fn a_boot_record_carries_the_effective_ceilings() {
    let r = root();
    let j = journal(r.path());
    let c = Change::boot_settings(
        ChangeOutcome::Applied,
        &[
            // A fixture, not the real set: this crate renders whatever pairs it is handed, and the
            // roster of effective ceilings is `vike_boot::boot_ceilings`' (tested there).
            ("config.store_root", Some("/srv/vike/market_data/hist")),
            ("policy.order_value_max", Some("250")),
            ("policy.market_slippage", None),
            ("policy.halt_admit", Some("admit")),
        ],
    );
    let path = j.append(T, &c).expect("append");
    let v = &read_lines(&path)[0];
    assert_eq!(v["kind"], KIND_BOOT_SETTINGS);
    assert_eq!(v["actor"]["origin"], "boot");
    let s = v["target"]["settings"].as_array().unwrap();
    assert_eq!(s.len(), 4);
    assert_eq!(s[1][0], "policy.order_value_max");
    assert_eq!(s[1][1], "250");
    assert!(s[2][1].is_null(), "an unset ceiling is null, not a missing pair: {v}");
}

/// A venue mount records the tier asked for and, for an account that does NOT RUN, no effective
/// tier at all and the block — the record that answers the question a per-venue switch invites:
/// *"I set live, why does it not run?"* (decision 0156: an account runs at its tier or not at all,
/// so the record never names a paper tier it was not asked for).
#[test]
fn a_venue_mount_record_carries_the_tier_and_the_block_of_an_account_that_does_not_run() {
    let r = root();
    let j = journal(r.path());
    let c = Change::venue_mounted(
        ChangeOutcome::Applied,
        ChangeActor::Boot,
        Venue::Binance,
        AccountLabel::Default,
        vike_model::AccountTier::Live,
        None,
        Some(ArmingBlock::NoCredentials),
    );
    let path = j.append(T, &c).expect("append");
    let v = &read_lines(&path)[0];
    assert_eq!(v["kind"], KIND_VENUE_MOUNTED);
    assert_eq!(v["target"]["venue"], "binance");
    assert!(v["target"].get("account").is_none(), "the default account is an absent cell: {v}");
    assert_eq!(v["target"]["requested"], "live");
    assert!(v["target"].get("effective").is_none(), "no effective tier: it does not run: {v}");
    assert_eq!(v["target"]["block"], "no credentials");
    match c.target() {
        ChangeTarget::VenueMounted(t) => {
            assert!(t.diverged(), "asked live, runs nothing: a divergence")
        }
        other => panic!("expected a venue-mount target, got {other:?}"),
    }
}

/// ...and a mount that REACHED what it was asked for records no block — while still recording.
///
/// Both halves are the point. Writing the record on agreement is what makes the channel usable
/// at all: an absence proves nothing, because *"no record for bybit"* reads identically whether
/// bybit mounted cleanly or never mounted. Dropping the block is the other half — nothing was
/// refused here, and a block on a mount that got what it asked for would document a refusal
/// that never happened.
#[test]
fn a_mount_that_reached_its_tier_records_no_block() {
    let r = root();
    let j = journal(r.path());
    let c = Change::venue_mounted(
        ChangeOutcome::Applied,
        ChangeActor::Boot,
        Venue::Bybit,
        AccountLabel::Default,
        vike_model::AccountTier::Demo,
        Some(vike_model::AccountTier::Demo),
        // A caller that hands one anyway is NOT obeyed — the constructor decides from the
        // tiers, so a caller cannot stamp a refusal onto a mount that succeeded.
        Some(ArmingBlock::NoCredentials),
    );
    let path = j.append(T, &c).expect("append");
    let v = &read_lines(&path)[0];
    assert_eq!(v["kind"], KIND_VENUE_MOUNTED);
    assert_eq!(v["target"]["effective"], "demo");
    assert!(
        v["target"]["block"].is_null(),
        "a mount that got what it asked for carries no block: {v}"
    );
    match c.target() {
        ChangeTarget::VenueMounted(t) => {
            assert!(!t.diverged(), "demo asked and demo reached is not a divergence");
            assert_eq!(t.block(), None);
        }
        other => panic!("expected a venue-mount target, got {other:?}"),
    }
}

/// **A typed cell writes what its text cell wrote, byte for byte** (the strings audit, 2026-12-13): the venue mount's
/// venue, label and block and the credential record's tier were text the writer rendered; each is typed now, and
/// writes the same bytes. Every word a typed value can hold passed the old cleaning unchanged (`cap_bytes` of
/// `strip_control`: no control character, within `MAX_IDENT_BYTES`), so dropping the cleaning drops nothing; and the
/// whole target, field order and absences included, is the line the text cells wrote.
#[test]
fn venue_mount_words_are_what_the_text_cells_wrote() {
    let cleaned = |word: &str| cap_bytes(&strip_control(word), MAX_IDENT_BYTES);
    for venue in Venue::ALL {
        assert_eq!(cleaned(venue.word()), venue.word(), "{venue}");
    }
    for block in ArmingBlock::ALL {
        assert_eq!(cleaned(block.as_str()), block.as_str(), "{block:?}");
    }
    let longest = "Z".repeat(vike_model::accounts::account_keys::MAX_LABEL_LEN);
    assert_eq!(cleaned(&longest), longest, "the longest label");
    for tier in [AccountTier::Paper, AccountTier::Demo, AccountTier::Live] {
        assert_eq!(clean_ident(tier.as_str()), tier.as_str(), "{tier:?}");
    }
    assert_eq!(clean_ident(TIER_UNTIERED), TIER_UNTIERED);

    let target = |c: &Change| serde_json::to_string(c.target()).expect("a target serializes");
    let alt = AccountLabel::parse("ALT").expect("a label");
    let mount = |account, effective, block| {
        Change::venue_mounted(
            ChangeOutcome::Applied,
            ChangeActor::Boot,
            Venue::Ig,
            account,
            AccountTier::Live,
            effective,
            block,
        )
    };
    // the bytes the text cells wrote: `venue` the roster id, the label, `ArmingBlock::as_str`'s word
    assert_eq!(
        target(&mount(alt, None, Some(ArmingBlock::LiveCredentialsAbsent))),
        r#"{"venue":"ig","account":"ALT","requested":"live","block":"no live credentials"}"#
    );
    assert_eq!(
        target(&mount(AccountLabel::Default, None, Some(ArmingBlock::None))),
        r#"{"venue":"ig","requested":"live","block":""}"#,
        "the default account is absent, and a block of no words is the empty word it was"
    );
    assert_eq!(
        target(&mount(alt, Some(AccountTier::Live), Some(ArmingBlock::NoCredentials))),
        r#"{"venue":"ig","account":"ALT","requested":"live","effective":"live","block":null}"#
    );

    let credential = |tier| {
        Change::credential_write(
            ChangeOutcome::Applied,
            ChangeActor::Gui,
            "vike.db",
            "binance",
            tier,
            &["binance#7.API_KEY"],
        )
    };
    for (tier, cell) in [
        (ChangeCredentialTier::Account(AccountTier::Demo), "demo"),
        (ChangeCredentialTier::Untiered, "untiered"),
        (ChangeCredentialTier::NoTierPart, ""),
    ] {
        assert_eq!(
            target(&credential(tier)),
            format!(
                r#"{{"store":"vike.db","venue":"binance","tier":"{cell}","keys":["binance#7.API_KEY"],"count":1}}"#
            ),
            "{tier:?}"
        );
        assert_eq!(tier.to_string(), cell, "a log line prints the cell's word");
    }
}
