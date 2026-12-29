//! **Every link note renders back to the words the node wrote before it was typed** (decision 0319; the observe spec's
//! §3 rows T and D, and the node's half of row L), and a note the frame must cut or blank keeps a twin of the words it
//! carries.

use std::collections::BTreeSet;

use super::*;

/// Words a hole may carry: empty, braces (never a hole), quotes, non-ASCII.
const WORDS: [&str; 4] = ["", "{words} is {not} a hole", "a \"quoted\" name", "ЗАКАЗ ❌"];

/// `note` renders back: its checked code is its code, and its words, its `Display` and a screen's alike
/// (`vike_errors_table::words_of`), are `old`.
fn renders(note: &impl vike_errors::ErrorEnum, code: vike_errors::ErrorCode, old: &str) {
    assert_eq!(note.checked_error(), Some(code), "{old:?} does not render back");
    assert_eq!(note.to_string(), old, "its words are the old ones");
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)).as_deref(),
        Some(old),
        "a screen's words"
    );
}

/// Every [`NoteTradehubLink`] and [`NoteTradehubPriceLink`] variant at the edges its holes take, against the `format!`s
/// and literals `reteach.rs`, `venue_link.rs` and `price_links.rs` wrote, kept here; every id is built.
#[test]
fn every_link_note_renders_back_to_its_words() {
    use NoteTradehubLink as N;
    let mut built = BTreeSet::new();
    let mut link = |note: N, old: &str| {
        renders(&note, note.error_code(), old);
        built.insert(note.id().word());
    };
    for words in WORDS.map(str::to_string) {
        link(N::Said { words: words.clone() }, &words);
        link(N::NoAdapterRefused { words: words.clone() }, &words);
        let refused = format!("re-starting it was refused: {words}");
        link(N::NoAdapterRestartRefused { error: words.clone() }, &refused);
        let patience = format!("{:?}", std::time::Duration::from_secs(30));
        let asked =
            format!("it could not be restarted for {patience}, and is still asked for: {words}");
        link(N::NoAdapterStillAsked { patience, error: words.clone() }, &asked);
    }
    for (bound, stated) in [("live", "demo"), ("demo", "paper"), ("", "")] {
        let old = format!(
            "the restarted gatewayhub bound a client at tier {bound} but the account's row states {stated}"
        );
        link(N::BoundAtAnotherTier { bound: bound.into(), stated: stated.into() }, &old);
    }
    link(
        N::NoAdapterReported,
        "the gatewayhub reports none on this lease; its journal says why (TRADE-LINK)",
    );
    let effect = "every order and cancel of this account is refused, and nothing here starts it again. \
                  Fix the cause, then set the account's `account.active` off and on";
    link(N::NoAdapterEffect, effect);
    let every: BTreeSet<_> = NoteTradehubLinkId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every NoteTradehubLink id is built");

    for words in WORDS.map(str::to_string) {
        let note = NoteTradehubPriceLink::Lost { words: words.clone() };
        renders(&note, note.error_code(), &words);
    }
    assert_eq!(NoteTradehubPriceLinkId::ALL.len(), 1, "every NoteTradehubPriceLink id is built");
}

/// **A note the frame carries whole keeps its own twin; one it cuts or blanks keeps a twin of what it carries**
/// ([`framed`]): the words on the frame and the twin's words never differ.
#[test]
fn a_framed_note_twins_the_words_the_frame_carries() {
    let words = |twin: &Option<KeptError>| {
        twin.as_ref().map(|t| vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &t.code()))
    };
    let own = NoteTradehubLink::NoAdapterReported;
    let (text, twin) = framed(&own);
    assert_eq!(twin, own.checked_error().map(KeptError::from), "carried whole: its own id");
    assert_eq!(words(&twin).as_deref(), Some(text.as_str()));
    for long in ["x".repeat(1_000), "a line\nand another".to_string()] {
        let (text, twin) = framed(&NoteTradehubLink::NoAdapterRefused { words: long.clone() });
        assert_ne!(text, long, "the frame cut or blanked it");
        let said = NoteTradehubLink::Said { words: text.clone() };
        assert_eq!(
            twin,
            said.checked_error().map(KeptError::from),
            "a twin of what the frame carries"
        );
        assert_eq!(words(&twin).as_deref(), Some(text.as_str()));
    }
}
