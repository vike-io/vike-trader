use super::*;

fn file() -> &'static Path {
    Path::new("policy.toml")
}

#[test]
fn defaults_are_the_conservative_end() {
    let p = Policy::default();
    // ⚠ `None` — NO ceiling — and the reason is the box that has no row: when this key began to be
    // enforced its old default of `1.0` would have clamped every such deployment to 1x from a value
    // nobody wrote. A stored row is what sets a ceiling.
    assert_eq!(p.leverage_max, None, "a policy that says nothing caps NO leverage");
    assert_eq!(p.order_value_max, None);
    // `None`, NOT a number: every venue keeps its own historical band, byte-identically. A
    // default here would re-price the market orders of every existing deployment on upgrade.
    assert_eq!(p.market_slippage, None);
    // ⚠ `Admit`, NOT the stricter `Verify`, and here the conservative end is the PERMISSIVE
    // one — for once. `Verify` narrows what a halt lets OUT, i.e. what an operator can still
    // close with, so defaulting to it would change the behaviour of every existing deployment's
    // kill switch from a file nobody wrote. It is opt-in for the same reason `market_slippage`
    // is `None`.
    assert_eq!(p.halt_admit, HaltAdmit::Admit);
    // ⚠ ABSENT, like every other scalar. For one morning this assertion read
    // `assert_eq!(p.deadman_timeout_ms, DEFAULT_DEADMAN_TIMEOUT_MS)` — "the ONE default that
    // is the ARMED end" — and existed to make an "align it with the other scalars" edit a red
    // test. The alignment is now the ruling (the field's doc records why: the switch observes
    // silence, so an armed default halts every session-bounded venue at every close), and this
    // assertion is what makes a future "arm it by default, it is a safety switch" edit the red
    // test instead. `None` and `Some(0)` are DISTINCT here: the mount warns on the first only.
    assert_eq!(p.deadman_timeout_ms, None, "a policy that says nothing arms NO dead-man");
    assert_ne!(p.deadman_timeout_ms, Some(DEADMAN_DISABLED_MS), "absent is not explicit-off");
    assert_eq!(p.deadman_action, DeadManAction::CancelAllAndHalt);
}

// -- the dead-man switch ------------------------------------------------------------------

/// The key loads from the file, `0` is the EXPLICIT-off spelling and loads as `Some(0)` (so
/// the mount can tell it from an absent key and stay quiet), and an unmentioned key INHERITS
/// (the layered-patch contract — which here runs the safe way round too: a later layer that
/// says nothing cannot re-arm a switch an earlier one disabled, nor arm one no layer named).
#[test]
fn the_deadman_timeout_loads_disables_on_zero_and_inherits_when_unmentioned() {
    let mut p = Policy::default();
    // A patch that never names the key leaves it ABSENT — this is the "file with no line"
    // case the mount warns on, and it must not read as `Some(0)`.
    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.deadman_timeout_ms, None, "unmentioned on the first layer stays absent");

    let patch: PolicyPatch = toml::from_str("deadman_timeout_ms = 5000\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.deadman_timeout_ms, Some(5000));

    let patch: PolicyPatch = toml::from_str("deadman_timeout_ms = 0\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(
        p.deadman_timeout_ms,
        Some(DEADMAN_DISABLED_MS),
        "zero is legal, means OFF, and is DISTINCT from absent"
    );

    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.deadman_timeout_ms, Some(0), "an unmentioned key inherits — it must not re-arm");
}

/// The LINK dead-man's absent-is-ARMED rule, which is the OPPOSITE of the sibling above and is
/// therefore the one thing about this key worth pinning on its own. Absent ⇒ the default grace;
/// `0` ⇒ off; a written value ⇒ itself.
#[test]
fn the_link_deadman_grace_is_armed_when_absent_and_off_only_at_zero() {
    let mut p = Policy::default();
    assert_eq!(p.link_deadman_grace_ms, None, "the raw field is absent on a bare default");
    assert_eq!(
        p.link_deadman_grace_ms_effective(),
        Some(DEFAULT_LINK_DEADMAN_GRACE_MS),
        "a policy that says NOTHING arms the link switch — the whole M13 default"
    );

    let patch: PolicyPatch = toml::from_str("link_deadman_grace_ms = 45000\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.link_deadman_grace_ms_effective(), Some(45_000));

    let patch: PolicyPatch = toml::from_str("link_deadman_grace_ms = 0\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.link_deadman_grace_ms, Some(LINK_DEADMAN_DISABLED_MS));
    assert_eq!(
        p.link_deadman_grace_ms_effective(),
        None,
        "zero is the ONLY off — and unlike the silence switch it needs no warning, because \
             writing it is the only way to reach off"
    );

    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(
        p.link_deadman_grace_ms_effective(),
        None,
        "an unmentioned key inherits — a later layer's silence must not re-arm it"
    );
}

/// Every value in `1..30000` is refused BY NAME — below one ordinary reconnect the switch
/// trips on the venue's own backoff — and the refusal names the measured cycle and both legal
/// moves.
#[test]
fn a_link_grace_below_one_reconnect_is_rejected_naming_the_cycle_and_both_moves() {
    for v in [1u64, 500, 23_000, MIN_LINK_DEADMAN_GRACE_MS - 1] {
        let err = Policy::default()
            .apply(PolicyPatch { link_deadman_grace_ms: Some(v), ..Default::default() }, file())
            .expect_err("{v} ms must be refused");
        let msg = err.to_string();
        assert!(msg.starts_with(&format!("policy.toml: link_deadman_grace_ms = {v} ")), "{msg}");
        assert!(msg.contains("below the minimum armed grace 30000 ms"), "{msg}");
        assert!(msg.contains("23 s"), "cites the measured reconnect cycle: {msg}");
        assert!(msg.contains("Write 0 to disable"), "names the OFF spelling: {msg}");
    }
}

/// Above an hour is refused — a link dead-man that never fires — and the message names the
/// unit, because seconds-written-as-milliseconds is the typo that lands here.
#[test]
fn a_link_grace_above_an_hour_is_rejected_and_names_the_unit() {
    for v in [MAX_LINK_DEADMAN_GRACE_MS + 1, 120_000_000, u64::MAX] {
        let err = Policy::default()
            .apply(PolicyPatch { link_deadman_grace_ms: Some(v), ..Default::default() }, file())
            .expect_err("{v} ms must be refused");
        let msg = err.to_string();
        assert!(msg.starts_with(&format!("policy.toml: link_deadman_grace_ms = {v} ")), "{msg}");
        assert!(msg.contains("exceeds the maximum 3600000 ms"), "{msg}");
        assert!(msg.contains("MILLISECONDS"), "names the unit: {msg}");
    }
}

/// Every value in `1..1000` is refused BY NAME, naming the file — a sub-second dead-man is a
/// false halt on any quiet second — and the refusal tells the operator both legal moves.
#[test]
fn a_sub_second_deadman_timeout_is_rejected_naming_file_key_and_the_two_legal_moves() {
    for v in [1u64, 2, 500, 999] {
        let err = Policy::default()
            .apply(PolicyPatch { deadman_timeout_ms: Some(v), ..Default::default() }, file())
            .expect_err("{v} ms must be refused");
        let msg = err.to_string();
        assert!(msg.starts_with(&format!("policy.toml: deadman_timeout_ms = {v} ")), "{msg}");
        assert!(msg.contains("below the minimum armed timeout 1000 ms"), "{msg}");
        assert!(msg.contains("false halt"), "says what the value would DO: {msg}");
        assert!(msg.contains("Write 0 to disable"), "names the OFF spelling: {msg}");
    }
}

/// Above a day is refused too — a switch that never fires — and the message names the unit,
/// because seconds-written-as-milliseconds is the typo that lands here.
#[test]
fn a_deadman_timeout_above_a_day_is_rejected_and_names_the_unit() {
    // ⚠ `600_000_000` (a "600 s" slip written as microseconds) rather than `60_000_000`: the
    // latter is 16.7 HOURS, inside the day, and is accepted. A day is a wide ceiling.
    for v in [MAX_DEADMAN_TIMEOUT_MS + 1, 600_000_000, u64::MAX] {
        let err = Policy::default()
            .apply(PolicyPatch { deadman_timeout_ms: Some(v), ..Default::default() }, file())
            .expect_err("{v} ms must be refused");
        let msg = err.to_string();
        assert!(msg.starts_with(&format!("policy.toml: deadman_timeout_ms = {v} ")), "{msg}");
        assert!(msg.contains("exceeds the maximum 86400000 ms"), "{msg}");
        assert!(msg.contains("MILLISECONDS"), "names the unit: {msg}");
    }
}

/// Both bounds are inclusive on the legal side, and the disabling zero sits outside the range
/// rather than at its bottom — pinned so a `<=` slip on either comparison fails here.
#[test]
fn the_deadman_timeout_bounds_are_inclusive_and_zero_is_its_own_case() {
    for v in [
        DEADMAN_DISABLED_MS,
        MIN_DEADMAN_TIMEOUT_MS,
        RECOMMENDED_DEADMAN_TIMEOUT_MS,
        MAX_DEADMAN_TIMEOUT_MS,
    ] {
        let mut p = Policy::default();
        p.apply(PolicyPatch { deadman_timeout_ms: Some(v), ..Default::default() }, file())
            .unwrap_or_else(|e| panic!("{v} must be accepted: {e}"));
        assert_eq!(p.deadman_timeout_ms, Some(v));
    }
    // …and the recommendation is itself a legal armed value, or the warning would be
    // recommending a line the loader refuses.
    assert!(
        (MIN_DEADMAN_TIMEOUT_MS..=MAX_DEADMAN_TIMEOUT_MS).contains(&RECOMMENDED_DEADMAN_TIMEOUT_MS)
    );
}

/// The action loads by its file spelling, defaults to the HALTING one, and an unknown
/// spelling is refused at DESERIALIZATION naming the legal two — so `"halt"` or `"cancel"`
/// cannot load as something else.
#[test]
fn the_deadman_action_loads_and_an_unknown_spelling_names_the_legal_ones() {
    let mut p = Policy::default();
    let patch: PolicyPatch = toml::from_str("deadman_action = \"cancel_all\"\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.deadman_action, DeadManAction::CancelAll);

    let patch: PolicyPatch =
        toml::from_str("deadman_action = \"cancel_all_and_halt\"\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.deadman_action, DeadManAction::CancelAllAndHalt);

    for bad in ["halt", "cancel", "CancelAll", "CANCEL_ALL", "off", "true", ""] {
        let err = toml::from_str::<PolicyPatch>(&format!("deadman_action = {bad:?}\n"))
            .expect_err("{bad} must not load");
        let msg = err.to_string();
        for legal in [DeadManAction::CancelAllAndHalt, DeadManAction::CancelAll] {
            assert!(msg.contains(legal.as_str()), "{bad}: {} missing from {msg}", legal.as_str());
        }
    }
}

/// The serialized shape carries both keys as plain leaves — the timeout as JSON `null` when
/// absent (the `order_value_max` shape: a real leaf in JSON, an ABSENT key in TOML,
/// which is what lets `config show` report `default` for it) and as the integer when written;
/// the action as a string. The shape `crates/vike-config/src/provenance.rs`'s rows path into
/// and the templates are gated against. Pinned here because the `Serialize` impl is
/// hand-written, so a field added to the struct and forgotten there would otherwise vanish
/// from every disclosure surface at once.
#[test]
fn the_deadman_keys_serialize_as_leaves() {
    let json = serde_json::to_value(Policy::default()).expect("serializes");
    assert_eq!(json["deadman_timeout_ms"], serde_json::Value::Null, "absent is null, not 0");
    assert_eq!(json["deadman_action"], serde_json::json!("cancel_all_and_halt"));

    let written = Policy { deadman_timeout_ms: Some(60_000), ..Policy::default() };
    let json = serde_json::to_value(written).expect("serializes");
    assert_eq!(json["deadman_timeout_ms"], serde_json::json!(60_000));
}

// -- the per-mount loss budget -------------------------------------------------------------

/// ⚠ **A box that writes no row has NO mount budget.** The default is ABSENCE, not a number: any
/// positive default would latch (and, by default, flatten) a running deployment's mounts from a
/// row nobody wrote. The action defaults to the mode that stops the loss and is inert until a
/// budget is written.
#[test]
fn no_row_means_no_mount_budget() {
    let p = Policy::default();
    assert_eq!(p.mount_loss_max, None);
    assert_eq!(p.mount_loss_action, MountLossAction::Flatten);
    // A layer that names other keys leaves the budget absent.
    let mut p = Policy::default();
    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.mount_loss_max, None, "unmentioned stays absent");
}

/// The budget loads, an unmentioned key inherits (a later layer cannot clear it or move it), and
/// the action loads by its file spelling.
#[test]
fn the_mount_budget_loads_and_inherits_when_unmentioned() {
    let mut p = Policy::default();
    let patch: PolicyPatch =
        toml::from_str("mount_loss_max = 250.5\nmount_loss_action = \"cancel_only\"\n")
            .expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.mount_loss_max, Some(250.5));
    assert_eq!(p.mount_loss_action, MountLossAction::CancelOnly);

    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.mount_loss_max, Some(250.5), "an unmentioned key inherits");
    assert_eq!(p.mount_loss_action, MountLossAction::CancelOnly);

    let patch: PolicyPatch = toml::from_str("mount_loss_action = \"flatten\"\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.mount_loss_action, MountLossAction::Flatten);
    assert_eq!(p.mount_loss_max, Some(250.5), "the action alone does not touch the budget");
}

/// Refused BY NAME, never clamped: zero (a mount would latch at its first loss), a negative figure
/// and a non-finite one. The message names the key and the cure.
#[test]
fn a_mount_budget_of_zero_negative_or_not_a_number_is_refused_by_name() {
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut p = Policy::default();
        let err = p
            .apply(PolicyPatch { mount_loss_max: Some(bad), ..Default::default() }, file())
            .expect_err("a nonsense budget must not load");
        let msg = err.to_string();
        assert!(msg.contains("mount_loss_max"), "{bad}: the key is named: {msg}");
        assert_eq!(p.mount_loss_max, None, "{bad}: nothing was applied");
    }
}

/// An unknown action spelling is refused at DESERIALIZATION naming the legal two, so `"close"` or
/// `"Flatten"` cannot load as the other mode.
#[test]
fn an_unknown_mount_loss_action_names_the_legal_ones() {
    for bad in ["close", "cancel", "Flatten", "CANCEL_ONLY", "off", "true", ""] {
        let err = toml::from_str::<PolicyPatch>(&format!("mount_loss_action = {bad:?}\n"))
            .expect_err("{bad} must not load");
        let msg = err.to_string();
        for legal in MountLossAction::WORDS {
            assert!(msg.contains(legal), "{bad}: {legal} missing from {msg}");
        }
    }
}

/// Both keys are plain leaves of the hand-written `Serialize` (the budget `null` when absent, the
/// `order_value_max` shape), so `config show` reports `default` for a box with no row.
#[test]
fn the_mount_budget_keys_serialize_as_leaves() {
    let json = serde_json::to_value(Policy::default()).expect("serializes");
    assert_eq!(json["mount_loss_max"], serde_json::Value::Null, "absent is null, not 0");
    assert_eq!(json["mount_loss_action"], serde_json::json!("flatten"));
    let written = Policy {
        mount_loss_max: Some(50.0),
        mount_loss_action: MountLossAction::CancelOnly,
        ..Policy::default()
    };
    let json = serde_json::to_value(written).expect("serializes");
    assert_eq!(json["mount_loss_max"], serde_json::json!(50.0));
    assert_eq!(json["mount_loss_action"], serde_json::json!("cancel_only"));
}

// -- the per-mount leverage cap ------------------------------------------------------------

/// ⚠ **No row is NO cap**, `null` in `config show`; a written figure loads, inherits when a later
/// layer does not mention it, and leaves the loss budget alone. `1` is the edge, "no leverage".
#[test]
fn the_mount_leverage_cap_is_absent_by_default_and_loads_from_its_row() {
    assert_eq!(Policy::default().mount_leverage_max, None);
    let json = serde_json::to_value(Policy::default()).expect("serializes");
    assert_eq!(json["mount_leverage_max"], serde_json::Value::Null, "absent is null, not 1");

    let mut p = Policy::default();
    let patch: PolicyPatch = toml::from_str("mount_leverage_max = 3.0\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.mount_leverage_max, Some(3.0));
    assert_eq!(p.mount_loss_max, None, "the cap does not write the loss budget");
    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.mount_leverage_max, Some(3.0), "an unmentioned key inherits");

    p.apply(PolicyPatch { mount_leverage_max: Some(1.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.mount_leverage_max, Some(1.0), "1x is a cap");
}

/// Refused BY NAME, never clamped: under 1x, zero, negative and non-finite.
#[test]
fn a_mount_leverage_cap_under_one_or_not_a_number_is_refused_by_name() {
    for bad in [0.99, 0.0, -2.0, f64::NAN, f64::INFINITY] {
        let mut p = Policy::default();
        let err = p
            .apply(PolicyPatch { mount_leverage_max: Some(bad), ..Default::default() }, file())
            .expect_err("a nonsense cap must not load");
        let msg = err.to_string();
        assert!(msg.contains("mount_leverage_max"), "{bad}: the key is named: {msg}");
        assert_eq!(p.mount_leverage_max, None, "{bad}: nothing was applied");
    }
}

/// The knob loads from the file it is supposed to live in, both ways round, and an unmentioned
/// key inherits rather than resetting (the layered-patch contract).
#[test]
fn halt_admit_loads_from_the_policy_file_and_inherits_when_unmentioned() {
    let mut p = Policy::default();
    let patch: PolicyPatch = toml::from_str("halt_admit = \"verify\"\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.halt_admit, HaltAdmit::Verify);

    // A later layer naming only another key must not reset it back to `admit`.
    p.apply(PolicyPatch { leverage_max: Some(5.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.halt_admit, HaltAdmit::Verify, "an unmentioned key inherits");

    // …and it can be set back explicitly.
    let patch: PolicyPatch = toml::from_str("halt_admit = \"admit\"\n").expect("parses");
    p.apply(patch, file()).unwrap();
    assert_eq!(p.halt_admit, HaltAdmit::Admit);
}

/// An illegal mode is refused BY NAME at load, with the legal set in the message — including
/// `"refuse"`, the mode this design deliberately does not offer (it disarmed the panic button
/// in exactly the situations that halt on their own). An operator must not be able to write a
/// mode that silently loads as something else.
#[test]
fn an_unknown_halt_admit_mode_is_rejected_and_names_the_legal_ones() {
    for bad in ["refuse", "Verify", "VERIFY", "off", "true", ""] {
        let err = toml::from_str::<PolicyPatch>(&format!("halt_admit = {bad:?}\n"))
            .expect_err("{bad} must not load");
        let msg = err.to_string();
        assert!(msg.contains("admit") && msg.contains("verify"), "{bad}: {msg}");
    }
}

/// The tombstone REFUSES rather than ignoring — and the refusal has to be actionable, because
/// the operator who wrote this key wanted a real protection that exists in a different file.
#[test]
fn the_removed_max_total_exposure_key_is_refused_and_names_where_it_lives_now() {
    let err = Policy::default()
        .apply(PolicyPatch { max_total_exposure: Some(25_000.0), ..Default::default() }, file())
        .expect_err("a ceiling nothing reads must not load silently");
    let msg = err.to_string();
    assert!(msg.starts_with("policy.toml: max_total_exposure = 25000 "), "{msg}");
    assert!(msg.contains("no longer a policy key"), "says it is gone: {msg}");
    assert!(msg.contains("[risk]"), "names the table that replaces it: {msg}");
    assert!(msg.contains("RiskGate"), "names what actually enforces it: {msg}");
    // …and the redirect must NOT be sold as an equivalence. The operator who wrote THIS key
    // wanted a book-wide ceiling; the run-profile key they are sent to caps ONE symbol at ONE
    // venue (`vike_model::RiskLimits::max_total_exposure`'s doc is the authority, pinned by
    // `crates/vike-execution/tests/risk/risk_lane_pricing.rs`'s
    // `max_total_exposure_is_scoped_to_one_venue_and_one_symbol`). Describing it as aggregate
    // would re-create this very field's defect one file over: a number that looks like the
    // protection asked for and is N× weaker.
    // ⚠ The refusal offers the aggregate too, so the disclaimer is carried by the CONTRAST —
    // "Per INSTRUMENT" against "Per ACCOUNT" — rather than by a negation. What must not weaken
    // is that the per-symbol redirect still declares its scope.
    assert!(
        msg.contains("ONE SYMBOL at ONE VENUE") && msg.contains("Per ACCOUNT"),
        "the refusal must state the per-instrument replacement's REAL scope AND offer the \
             aggregate as a separate answer, so neither is mistaken for the other: {msg}"
    );
    // ⚠ The refusal must hand the operator the aggregate key by name, and the verb that writes
    // the row, or this tombstone sends someone who asked for a book-wide ceiling to a
    // per-symbol one and stops there.
    assert!(
        msg.contains("`policy.account_positions_value_max`")
            && msg.contains("vike-trader config set"),
        "must name the ACCOUNT-aggregate ceiling that now exists, and the verb that writes it: \
         {msg}"
    );
    assert!(
        msg.contains("`vike-trader config unset policy.max_total_exposure`")
            && msg.contains("seal"),
        "a stale row is removed with the verb that moves the adoption seal's count with it, \
         named with the exact key: {msg}"
    );
    // The whole sentence: no file or line is left to name (decision 0086), the removal is neither
    // owed nor a hand DELETE the seal refuses, and the old "it does not exist" sentence is gone.
    assert_eq!(
        msg,
        "policy.toml: max_total_exposure = 25000 is no longer a policy key — it was read by \
         NOTHING here, so it capped nothing. Two ceilings replace it, and WHICH ONE YOU WANT \
         DEPENDS ON WHAT YOU MEANT. Per INSTRUMENT: `position_value_max` in your RUN PROFILE's \
         `[risk]` table (vike_model::ProfileRisk -> RiskLimits), which RiskGate evaluates on \
         every order and which a live mount already refuses to start without — it caps ONE \
         SYMBOL at ONE VENUE, so size it per instrument. Per ACCOUNT — the aggregate this key's \
         NAME reads as: the `policy.account_positions_value_max` row (`vike-trader config set`), which \
         caps the whole account's projected open notional across every symbol and denies with \
         `over-account-exposure`. A stored row under this key is removed with `vike-trader config \
         unset policy.max_total_exposure` (the seal's row count moves with it in one \
         transaction; a hand DELETE would trip the seal instead), and a store that carries one \
         cannot load until it is gone."
    );
}

/// The ACCOUNT-aggregate ceiling loads, validates like its per-order sibling, and is ABSENT by
/// default — the three facts a `Policy` field owes before anything downstream may trust it.
///
/// ⚠ The absent arm is not decoration: this key's default is the UNCAPPED end (see the field's
/// own doc for why upgrade safety outranks the conservative default here), so a change that
/// gave it a number would silently start refusing orders on live accounts from a file nobody
/// wrote. That is the failure this arm exists to catch.
#[test]
fn the_account_ceiling_loads_validates_and_is_absent_by_default() {
    assert_eq!(
        Policy::default().account_positions_value_max,
        None,
        "no policy rows ⇒ no account ceiling ⇒ the gate is byte-identical to before it existed"
    );
    let mut p = Policy::default();
    p.apply(
        PolicyPatch { account_positions_value_max: Some(25_000.0), ..Default::default() },
        file(),
    )
    .expect("a positive finite ceiling must load");
    assert_eq!(p.account_positions_value_max, Some(25_000.0));
    // …and the refusals are the sibling's, by name and with the file attached. ZERO is the
    // interesting one: it would deny every opening order, i.e. a kill switch spelled sideways,
    // and this workspace has a real one for that.
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let err = Policy::default()
            .apply(
                PolicyPatch { account_positions_value_max: Some(bad), ..Default::default() },
                file(),
            )
            .expect_err("{bad} must not load as an account ceiling");
        let msg = err.to_string();
        assert!(
            msg.contains("policy.toml") && msg.contains("account_positions_value_max"),
            "{bad}: the refusal must name the file and the key: {msg}"
        );
    }
}

/// …and it is refused on its own merits, not merely as a side effect of validation: a value
/// that would have PASSED `check_positive` still fails, and an out-of-range one does not
/// silently take the old "not finite / not positive" path instead.
#[test]
fn the_tombstone_refuses_every_value_including_ones_that_used_to_be_valid() {
    for v in [1.0, 25_000.0, f64::MAX, -1.0, 0.0, f64::NAN] {
        let err = Policy::default()
            .apply(PolicyPatch { max_total_exposure: Some(v), ..Default::default() }, file())
            .expect_err("{v} must be refused");
        assert!(err.to_string().contains("no longer a policy key"), "{v}: {err}");
    }
}

/// The tombstone is NOT a general amnesty on unknown keys: `deny_unknown_fields` still rejects
/// a genuine typo by name, which is the property that makes a mistyped ceiling visible.
#[test]
fn a_mistyped_key_is_still_rejected_by_name() {
    let err = toml::from_str::<PolicyPatch>("max_total_exposur = 1.0\n")
        .expect_err("a typo must not be accepted");
    assert!(err.to_string().contains("max_total_exposur"), "{err}");
}

#[test]
fn a_market_slippage_band_inside_the_range_is_accepted() {
    let mut p = Policy::default();
    p.apply(PolicyPatch { market_slippage: Some(0.002), ..Default::default() }, file()).unwrap();
    assert_eq!(p.market_slippage, Some(0.002));
    // Both endpoints are legal.
    for v in [MIN_MARKET_SLIPPAGE, MAX_MARKET_SLIPPAGE] {
        let mut p = Policy::default();
        p.apply(PolicyPatch { market_slippage: Some(v), ..Default::default() }, file()).unwrap();
        assert_eq!(p.market_slippage, Some(v));
    }
}

/// The money case: "set it to 50% so orders always fill" is refused BY NAME, at the file, rather
/// than silently clamped — an operator who wrote it must learn that they do not have it.
#[test]
fn a_market_slippage_band_above_the_ceiling_is_rejected_naming_file_key_and_bound() {
    let err = Policy::default()
        .apply(PolicyPatch { market_slippage: Some(0.5), ..Default::default() }, file())
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.starts_with("policy.toml: market_slippage = 0.5 "), "{msg}");
    assert!(msg.contains("exceeds the allowed maximum 0.05"), "{msg}");
}

/// A band too tight to cross the book cancels unfilled — on a tripped stop, an exit that did not
/// happen. Also refused, and the message says why rather than just quoting a number.
#[test]
fn a_market_slippage_band_below_the_floor_is_rejected() {
    let err = Policy::default()
        .apply(PolicyPatch { market_slippage: Some(0.0), ..Default::default() }, file())
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("below the allowed minimum 0.001"), "{msg}");
    assert!(msg.contains("did not exit"), "{msg}");
}

#[test]
fn a_non_finite_market_slippage_band_is_rejected() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let err = Policy::default()
            .apply(PolicyPatch { market_slippage: Some(bad), ..Default::default() }, file())
            .unwrap_err();
        assert!(err.to_string().contains("market_slippage"), "{err}");
    }
}

/// The two edges must agree on WHICH values are in bounds: this file edge (which rejects,
/// naming the key) and the wire edge (`vike_bridge_core::market_slippage`, which clamps) both
/// answer to `vike_model`'s range test. Driven off that predicate rather than restating the
/// numbers, so a bound that moved in one place and not the other fails here.
#[test]
fn accepted_bands_are_exactly_those_vike_model_calls_usable() {
    use vike_model::market_slippage::is_usable_market_slippage;
    for v in [
        0.0,
        0.0009,
        MIN_MARKET_SLIPPAGE,
        0.002,
        0.01,
        MAX_MARKET_SLIPPAGE,
        0.0500001,
        0.5,
        f64::NAN,
        f64::INFINITY,
    ] {
        let accepted = Policy::default()
            .apply(PolicyPatch { market_slippage: Some(v), ..Default::default() }, file())
            .is_ok();
        assert_eq!(
            accepted,
            is_usable_market_slippage(v),
            "the file edge and vike-model disagree about {v}"
        );
    }
}

#[test]
fn an_unmentioned_key_is_inherited_not_reset() {
    let mut p = Policy::default();
    p.apply(PolicyPatch { leverage_max: Some(10.0), ..Default::default() }, file()).unwrap();
    // A second patch naming only the band must not reset leverage_max to the code default.
    p.apply(PolicyPatch { market_slippage: Some(0.01), ..Default::default() }, file()).unwrap();
    assert_eq!(p.leverage_max, Some(10.0));
    assert_eq!(p.market_slippage, Some(0.01));
}

/// The SECOND tombstone: `[rate] max_utilization` was a ceiling on a preference nothing read.
///
/// It is refused rather than dropped for the same reason `max_total_exposure` is — an operator
/// who wrote it believes a pacing limit is armed, and `deny_unknown_fields`' generic "unknown
/// field" would tell them only that the key is wrong. Every value is refused, including ones
/// that used to VALIDATE (`0.6`) and ones that used to be rejected by the bounds (`1.5`,
/// `0.001`): the key means nothing now, so accepting any of them would be the false confirmation
/// this whole taxonomy exists to prevent.
#[test]
fn the_removed_rate_max_utilization_key_is_refused_and_names_where_the_number_lives_now() {
    for v in [0.6, 1.5, 0.001, 0.95, 0.05] {
        let err = Policy::default()
            .apply(
                PolicyPatch {
                    rate: Some(RatePolicyPatch { max_utilization: Some(v) }),
                    ..Default::default()
                },
                file(),
            )
            .expect_err("a ceiling that bounded nothing must not load silently");
        let msg = err.to_string();
        assert!(msg.starts_with("policy.toml: rate.max_utilization = "), "{msg}");
        assert!(msg.contains("no longer a policy key"), "says it is gone: {msg}");
        assert!(
            msg.contains("preferences.rate_utilization"),
            "names the dead value it clamped: {msg}"
        );
        assert!(
            msg.contains("DEFAULT_UTILIZATION"),
            "names where the number really comes from: {msg}"
        );
        assert!(
            msg.contains("`vike-trader config unset policy.rate.max_utilization`")
                && msg.contains("seal"),
            "a stale row is removed with the verb that moves the adoption seal's count with it, \
             named with the exact key: {msg}"
        );
        // The whole sentence: the removal is neither owed nor a hand DELETE the seal refuses, and
        // no settings file is a remedy (decision 0086).
        assert_eq!(
            msg,
            format!(
                "policy.toml: rate.max_utilization = {v} is no longer a policy key — it clamped \
                 `preferences.rate_utilization`, which was read by NOTHING, so this ceiling \
                 bounded nothing. Every pacer takes its target fraction from the compiled-in \
                 vike_model::rate_limits::DEFAULT_UTILIZATION instead (a \
                 `preferences.rate_utilization` row has the same problem). A stored row under \
                 this key is removed with `vike-trader config unset policy.rate.max_utilization` \
                 (the seal's row count moves with it in one transaction; a hand DELETE would trip \
                 the seal instead), and a store that carries one cannot load until it is gone. \
                 The knob returns, per-venue, when vike_model::RateLimitConfig can reach a pacer"
            )
        );
    }
}

/// An EMPTY `[rate]` table is not an operator claiming a ceiling, so it loads — the refusal is
/// keyed on the value, exactly like the `max_total_exposure` tombstone.
#[test]
fn an_empty_rate_table_is_not_refused() {
    Policy::default()
        .apply(PolicyPatch { rate: Some(RatePolicyPatch::default()), ..Default::default() }, file())
        .expect("`[rate]` with nothing in it claims nothing");
}

#[test]
fn sub_1x_leverage_is_rejected() {
    let err = Policy::default()
        .apply(PolicyPatch { leverage_max: Some(0.0), ..Default::default() }, file())
        .unwrap_err();
    assert!(err.to_string().starts_with("policy.toml: leverage_max = 0 "), "{err}");
}

/// **The leverage ceiling is REFUSED, never clamped, for every value that is not a leverage** — a
/// ceiling is narrowed into the run profile's number, so a nonsense one must stop at the edge
/// (the write and the load share this apply). The refused value leaves the policy untouched.
#[test]
fn a_leverage_ceiling_that_is_not_a_leverage_is_refused_and_leaves_the_policy_alone() {
    for bad in [0.0, 0.5, 0.999, -3.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut p = Policy::default();
        let err = p
            .apply(PolicyPatch { leverage_max: Some(bad), ..Default::default() }, file())
            .expect_err("a value that is not a leverage must be refused");
        assert!(err.to_string().contains("leverage_max"), "{bad}: {err}");
        assert_eq!(p.leverage_max, None, "{bad}: a refused value must set nothing");
    }
    // …and the edge is exactly 1.0: `1.0` is "no leverage" and a valid ceiling.
    let mut p = Policy::default();
    p.apply(PolicyPatch { leverage_max: Some(1.0), ..Default::default() }, file()).unwrap();
    assert_eq!(p.leverage_max, Some(1.0));
}

#[test]
fn a_zero_money_ceiling_is_rejected_rather_than_silently_halting_trading() {
    let err = Policy::default()
        .apply(PolicyPatch { order_value_max: Some(0.0), ..Default::default() }, file())
        .unwrap_err();
    assert!(err.to_string().contains("order_value_max"), "{err}");
    assert!(err.to_string().contains("denies every order"), "{err}");
}

/// **The retired arming keys are unknown keys now** — refused BY NAME by `deny_unknown_fields`,
/// with no tombstone (decision 0117: retired names just stop being read). An account's tier and
/// its exposure figure are rows of the `account` table (decision 0119), and a leftover row under
/// one of these keys must stop the load rather than read as a ceiling it no longer is.
#[test]
fn the_retired_arming_keys_are_refused_by_name() {
    for (key, text) in [
        ("venues", "[venues]\nbybit = \"live\"\n"),
        ("accounts", "[accounts.bybit]\nALT = \"demo\"\n"),
        ("account_exposure", "[account_exposure.bybit]\nDEFAULT = 5000.0\n"),
    ] {
        let err = toml::from_str::<PolicyPatch>(text).expect_err("{key} must not load");
        assert!(err.to_string().contains(key), "{key}: the refusal must name the key: {err}");
    }
}

/// `Policy` serializes no MAP: every leaf is a scalar, so no venue- or account-keyed space hides
/// from `deny_unknown_fields` or from the provenance walk.
#[test]
fn the_policy_serializes_no_map() {
    let json = serde_json::to_value(Policy::default()).expect("serializes");
    let object = json.as_object().expect("an object");
    assert_eq!(object.len(), POLICY_SERIALIZED_FIELDS, "the const counts the emitted fields");
    for (key, value) in object {
        assert!(!value.is_object() && !value.is_array(), "`{key}` is not a scalar leaf: {value}");
    }
}

/// **The five ceilings the trading names renamed refuse their OLD names** (`POLICY_KEY_RENAMES`), at
/// the write and the load (`Policy::apply`, the one path both take): each names the new key and the
/// number, nothing is applied, and the NEW key carries the very same ceiling. Driven by the old
/// key's TOML name, so the tombstones' order against the table is held too.
#[test]
fn every_renamed_ceiling_refuses_its_old_name_and_reads_under_its_new_one() {
    for (old, new) in POLICY_KEY_RENAMES {
        let patch: PolicyPatch = toml::from_str(&format!("{old} = 250.0\n")).expect("parses");
        let mut p = Policy::default();
        let err = p.apply(patch, file()).expect_err("an old name is never read");
        let msg = err.to_string();
        assert!(msg.starts_with(&format!("policy.toml: {old} = 250 ")), "{old}: {msg}");
        assert!(msg.contains(&format!("it is `policy.{new}` now, the same number")), "{msg}");
        assert!(msg.contains("vike-trader config rename-keys --yes"), "{msg}");
        assert!(msg.contains(&format!("vike-trader config unset policy.{old}")), "{msg}");
        assert_eq!(p, Policy::default(), "{old}: a refused key sets nothing");

        let patch: PolicyPatch = toml::from_str(&format!("{new} = 250.0\n")).expect("parses");
        p.apply(patch, file()).unwrap_or_else(|e| panic!("{new} loads: {e}"));
        let json = serde_json::to_value(&p).expect("serializes");
        assert_eq!(json[new], serde_json::json!(250.0), "{new} holds the old key's number");
    }
}
