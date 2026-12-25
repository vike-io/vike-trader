//! The `sent` line `trade account halt|reduce|resume` prints (`ACCOUNT_STATE_SENT`).
use super::ACCOUNT_STATE_SENT;

/// The line is honest: it does not say `accepted` (the word every verb whose Ack is its verdict prints)
/// and it says where the applied state is read.
#[test]
fn the_account_state_line_says_sent_and_where_to_look() {
    assert!(!ACCOUNT_STATE_SENT.contains("accepted"), "{ACCOUNT_STATE_SENT}");
    assert!(ACCOUNT_STATE_SENT.starts_with("sent"), "{ACCOUNT_STATE_SENT}");
    assert!(ACCOUNT_STATE_SENT.contains("trade status"), "{ACCOUNT_STATE_SENT}");
}
