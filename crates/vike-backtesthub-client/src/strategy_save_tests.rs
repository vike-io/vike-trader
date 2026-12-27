use super::*;

fn traded() -> Result<Vec<String>, String> {
    Ok(vec!["the daemon profile `p`'s mount bybit BTCUSDT.P 1m".to_string()])
}

/// The module doc's table, row by row.
#[test]
fn the_live_save_verdict_follows_the_table() {
    assert_eq!(
        live_save_verdict("a.rs", false, Ok(Vec::new()), false, false),
        Ok(()),
        "not traded"
    );
    let below = live_save_verdict("a.rs", false, traded(), false, true).expect_err("below trader");
    assert_eq!(below.id(), RefusalBacktesthubStrategySaveId::LiveBelowTrader);
    let unconfirmed =
        live_save_verdict("a.rs", false, traded(), true, false).expect_err("no confirm");
    assert_eq!(unconfirmed.id(), RefusalBacktesthubStrategySaveId::LiveUnconfirmed);
    assert!(unconfirmed.to_string().contains("BTCUSDT.P"), "{unconfirmed}");
    assert_eq!(live_save_verdict("a.rs", false, traded(), true, true), Ok(()), "confirmed");
    let unread =
        live_save_verdict("a.rs", false, Err("busy".into()), true, true).expect_err("unread");
    assert_eq!(unread.id(), RefusalBacktesthubStrategySaveId::LiveUnread);
}

/// **A write into the strategy library is refused for every writer** (the owner's ruling of 2026-12-10), `admin`
/// and a confirmation included, whether or not a mount trades it, in words naming where the library is edited.
#[test]
fn a_library_write_is_refused_whoever_asks() {
    for (traded, may_confirm, confirm_live) in
        [(Ok(Vec::new()), true, true), (traded(), true, true), (Ok(Vec::new()), false, false)]
    {
        let refused = live_save_verdict(
            "vendor/vike-strategies/trend/x.rs",
            true,
            traded,
            may_confirm,
            confirm_live,
        )
        .expect_err("the library is read-only");
        assert_eq!(refused.id(), RefusalBacktesthubStrategySaveId::LibraryWrite);
        let words = refused.to_string();
        assert!(
            words.contains("repository's `strategies/`") && words.contains("Copy it"),
            "{words}"
        );
    }
}

/// The refusal as the client returns it: the frame the server answers (`crate::refusals::call_error`).
fn returned(refusal: RefusalBacktesthubStrategySave) -> vike_hub_protocol::call::HubCallError {
    crate::refusals::call_error(refusal.into())
}

/// **Studio asks for a confirmation on the confirm refusal's ID alone, never on its words** (the strings audit's §6
/// D2): a refusal of another id whose words name the confirm id (a file so named) asks nothing, nor do words with no
/// id (an older server's `Error`), where the old `contains("[<id>]")` asked for both.
#[test]
fn only_the_confirm_refusal_asks_for_a_confirmation() {
    use vike_hub_protocol::call::HubCallError;
    let unconfirmed =
        live_save_verdict("a.rs", false, traded(), true, false).expect_err("no confirm");
    assert!(asks_live_confirm(&returned(unconfirmed.clone())));
    let below = live_save_verdict("a.rs", false, traded(), false, false).expect_err("below trader");
    assert!(!asks_live_confirm(&returned(below)));
    let library = live_save_verdict("a.rs", true, traded(), true, false).expect_err("library");
    assert!(!asks_live_confirm(&returned(library)), "a library write is never confirmable");
    let confirm_word = RefusalBacktesthubStrategySaveId::LiveUnconfirmed.word();
    let named = format!("[{confirm_word}].rs");
    let below_named =
        live_save_verdict(&named, false, traded(), false, false).expect_err("below trader");
    assert!(below_named.rendered().contains(&format!("[{confirm_word}]")), "the words name it");
    assert!(!asks_live_confirm(&returned(below_named)), "an id, not words, asks");
    let words_only = HubCallError::Refused { id: None, text: unconfirmed.rendered(), error: None };
    assert!(!asks_live_confirm(&words_only), "words with no id ask nothing");
}
