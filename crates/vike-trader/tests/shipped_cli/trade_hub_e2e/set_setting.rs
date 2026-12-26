//! A settings write asks ONE question: `set-setting` over the REPL, with and without `--yes`.

use super::*;

/// The REPL line both settings cases send. The `policy.` key is a risk ceiling — the key class the
/// deleted retype was demanded for — so the case that used to need it most is the one pinned.
const SET_CEILING_LINE: &str = "set-setting policy.order_value_max 250";

/// The ceiling's CURRENT value as the node renders it (`SettingsShow`'s effective row) — read the
/// same way the REPL reads it, so the assertion below is about the `old → new` line and not about
/// how a float prints.
fn ceiling_as_the_node_renders_it(addr: SocketAddr) -> String {
    let show = vike_tradehub_client::settings_show(addr, OBSERVE_KEY.as_bytes())
        .expect("the node serves its settings");
    show.rows
        .into_iter()
        .find(|r| r.key == "policy.order_value_max")
        .expect("the node carries the ceiling row")
        .value
}

/// **A policy `set-setting` goes out after ONE `confirm? [y/N]`** (`docs/decisions/0086` point 7).
///
/// The session is `set-setting …`, `y`, `quit`. Against the retype build the SECOND prompt read
/// `quit` as the retyped key, called it a mismatch and aborted — so the node's row still held its
/// old value, which is the assertion that carries the weight: a printed line is not a write.
#[test]
fn a_policy_set_setting_goes_out_after_one_confirm() {
    let node_settings = node_settings_with_ceiling("100");
    let (_mount, addr) = spawn_hub_with_settings(node_settings.path());
    let settings = common::device_settings_dir(CONTROL_KEY);
    let old = ceiling_as_the_node_renders_it(addr);

    let run = run_trade_with(
        addr,
        settings.path(),
        &[],
        &[SET_CEILING_LINE, "y"],
        Liveness::ReadsEveryLine,
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);

    assert!(run.ok, "the session must exit cleanly\n{transcript}");
    assert_eq!(
        stored_ceiling(node_settings.path()).as_deref(),
        Some("250"),
        "ONE y/N must be all a settings write takes — the node's row must hold the new value\n\
         {transcript}"
    );
    // The line the operator confirms AGAINST: the node's current value, then the new one — printed
    // with the preview, so it lands before the write's own result line.
    let change = format!("policy.order_value_max: {old} → 250");
    let at = |needle: &str| run.stdout.lines().position(|l| l.contains(needle));
    let (Some(preview), Some(written)) = (at(&format!("change: {change}")), at("written:")) else {
        panic!("both the `change:` preview line and the `written:` result must print\n{transcript}")
    };
    assert!(preview < written, "the old → new line must come BEFORE the send\n{transcript}");
    assert!(
        run.stdout.contains("applies at the next restart"),
        "a policy key is never hot, so the node says restart — and the REPL must say so\n\
         {transcript}"
    );
    assert!(
        !run.stdout.to_ascii_lowercase().contains("retype"),
        "no retype, in any wording\n{transcript}"
    );
}

/// **`--yes` covers the settings write like every other write verb.** The retype used to be the one
/// prompt `--yes` could not answer, which made a policy write the only REPL line a script could not
/// complete: here the retype prompt read `quit` and the write never happened.
#[test]
fn a_policy_set_setting_under_yes_goes_out_with_no_prompt() {
    let node_settings = node_settings_with_ceiling("100");
    let (_mount, addr) = spawn_hub_with_settings(node_settings.path());
    let settings = common::device_settings_dir(CONTROL_KEY);

    let run = run_trade(addr, settings.path(), &[SET_CEILING_LINE], Liveness::ReadsEveryLine);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);

    assert!(run.ok, "the session must exit cleanly\n{transcript}");
    assert_eq!(
        stored_ceiling(node_settings.path()).as_deref(),
        Some("250"),
        "under --yes the settings write needs no answer at all\n{transcript}"
    );
}
