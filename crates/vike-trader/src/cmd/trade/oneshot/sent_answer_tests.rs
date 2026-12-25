//! The `sent` lines of the commands the core decides after the Ack (`sent_answer`).
use super::*;

/// Every `sent` line reads as one: it never says `accepted`, and each new one says what the core's refusal
/// looks like. A command whose Ack is its answer has none.
#[test]
fn a_command_the_core_decides_after_the_ack_says_sent() {
    for (cmd, needle) in [
        (CommandWire::ReconcileConfirm { id: 1 }, "unknown alert id"),
        (CommandWire::ReconcileCancel { id: 1 }, "REFUSED, nothing sent"),
        (CommandWire::ResumeVenue { venue: "bybit".into(), force: false }, "OPERATOR RESUME"),
    ] {
        let (line, verify) = sent_answer(&cmd).expect("a sent command");
        assert!(line.starts_with("sent") && !line.contains("accepted"), "{line}");
        assert!(line.contains(needle), "{line}");
        assert_eq!(verify, "recent");
    }
    assert_eq!(sent_answer(&CommandWire::Cancel("c".into())), None);
}

/// The resume's log line is right on both kinds of server install (decision 0260): the supervisor's one log and a
/// system unit's journal.
#[test]
fn the_resume_names_the_log_of_both_server_installs() {
    let (line, _) = sent_answer(&CommandWire::ResumeVenue { venue: "bybit".into(), force: false })
        .expect("a sent command");
    assert!(line.contains("bin/vikectl logs | grep 'OPERATOR RESUME'"), "{line}");
    assert!(line.contains("journalctl -u vike-tradehub"), "{line}");
}
