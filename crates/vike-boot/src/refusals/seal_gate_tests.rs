use super::seal_gate;

/// A sound seal is silent on BOTH dispositions — this arm may not cost a healthy box anything.
#[test]
fn a_sound_seal_starts_under_either_disposition() {
    assert!(seal_gate(true, None).is_ok());
    assert!(seal_gate(false, None).is_ok());
}

/// The refusing root refuses, and the message carries the operator's way out BY CAUSE (decision
/// 0161): a refused ROW is removed with `config unset` (which `config check` prints the exact line
/// for), and a seal whose row COUNT is off has no command, so the nightly backup is named for it.
#[test]
fn an_unsound_seal_refuses_the_ordering_root_and_names_the_repair() {
    let err = seal_gate(true, Some("the settings rows have CHANGED since this box was adopted"))
        .expect_err("a root that places orders must not start on an unsound ceiling");
    assert!(err.contains("REFUSING TO START"), "{err}");
    assert!(err.contains("CHANGED since this box was adopted"), "the CAUSE survives: {err}");
    assert!(err.contains("NO SIZE CAP"), "…and what it would have cost: {err}");
    assert!(err.contains("config check"), "…and how to see WHICH row: {err}");
    assert!(
        err.contains("vike-trader config unset <section>.<key>"),
        "…the cure for a refused ROW: {err}"
    );
    assert!(err.contains("nightly backup"), "…and the cure that is left for a COUNT: {err}");
    assert!(
        !err.contains("no command repairs it"),
        "a refused row HAS a command; the sentence that denied it is gone: {err}"
    );
}

/// The complement, and it is the half that keeps the box repairable: every OTHER root carries
/// the same unsound seal and still boots, so `vike-trader config check` stays reachable to name
/// the row.
///
/// Without this assertion the test above is satisfied by making every root refuse, which is
/// exactly the failure the mark was introduced to remove.
#[test]
fn the_same_unsound_seal_does_not_stop_a_reporting_root() {
    assert!(
        seal_gate(false, Some("the settings rows have CHANGED since this box was adopted")).is_ok(),
        "a root that reports the mark must still boot — `config check` lives there"
    );
}
