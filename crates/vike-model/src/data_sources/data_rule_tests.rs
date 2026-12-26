//! The rule's row (its words, its one order, its refusals) and its one decision, [`DataRule::admits`].

use super::*;
use crate::{Feed, Venue};

/// The research cloud's row, as an example: every account kind, and three providers.
const CLOUD: &str =
    "exec_fill, exec_order,exec_forecast,exec_funding,equity,databento,tardis,alpaca";

fn binance() -> SeriesOrigin {
    SeriesOrigin::venue(Venue::Binance)
}

/// A row reads back in ONE order whatever order it was written in, repeats dropped, and shows as that row.
#[test]
fn a_row_reads_into_one_order_and_shows_as_it() {
    let rule = DataRule::parse(CLOUD).expect("the cloud's row reads");
    assert_eq!(
        rule.to_string(),
        "equity,exec_fill,exec_forecast,exec_funding,exec_order,alpaca,tardis,databento"
    );
    let shuffled = DataRule::parse(
        "alpaca,equity,tardis,exec_order,databento,exec_fill,exec_funding,exec_forecast,alpaca",
    );
    assert_eq!(shuffled, Some(rule.clone()));
    assert_eq!(DataRule::parse(&rule.to_string()), Some(rule), "the shown row reads back");
}

/// A word that is no kind and no provider is refused, a blank one too, and the lookup is EXACT: a feed's word (no
/// provider), a wrong case and an empty row all read as nothing.
#[test]
fn a_row_with_any_unknown_word_is_refused() {
    for row in
        ["", "exec_fill,,alpaca", "Alpaca", "EXEC_FILL", "news", "exec_fill,binance,nope", "fills"]
    {
        assert_eq!(DataRule::parse(row), None, "{row:?}");
    }
    assert!(Feed::from_word("news").is_some(), "the feed word above is a real feed's");
}

/// The words a refusal names are every kind's and every provider's, and the two vocabularies share none, so a row's
/// word means one thing.
#[test]
fn the_words_are_every_kind_then_every_provider_and_never_both() {
    let words = DataRule::words();
    for word in StoreKindId::WORDS.iter().chain(DataProvider::WORDS.iter()) {
        assert!(words.split(", ").any(|w| w == *word), "{word}");
        assert!(DataRule::parse(word).is_some(), "{word}");
    }
    for kind in StoreKindId::WORDS {
        assert_eq!(DataProvider::from_word(kind), None, "{kind} is a kind and a provider");
    }
}

/// No row closes nothing: the default admits every kind of every provider.
#[test]
fn the_default_rule_admits_everything() {
    let open = DataRule::default();
    assert!(open.is_open());
    for kind in StoreKindId::ALL {
        for provider in DataProvider::ALL {
            assert_eq!(
                open.admits(kind, Some(SeriesOrigin::Data(provider))),
                Ok(()),
                "{kind} {provider}"
            );
        }
        assert_eq!(open.admits(kind, None), Ok(()));
    }
}

/// A closed kind is refused whatever its provider (and when none is named); an open kind of an open provider is
/// admitted.
#[test]
fn a_closed_kind_is_refused_whatever_the_provider() {
    let rule = DataRule::parse(CLOUD).expect("reads");
    assert!(!rule.is_open());
    for kind in [StoreKindId::ExecFill, StoreKindId::ExecOrder, StoreKindId::Equity] {
        let refused = rule.admits(kind, Some(binance())).expect_err("closed");
        assert_eq!(refused.id(), RefusalDataRuleId::KindClosed);
        assert_eq!(rule.admits(kind, None).map_err(|r| r.id()), Err(RefusalDataRuleId::KindClosed));
    }
    assert!(
        rule.admits(StoreKindId::ExecFill, Some(binance()))
            .unwrap_err()
            .rendered()
            .contains("data.rule.kind_closed")
    );
    assert_eq!(rule.admits(StoreKindId::Bar, Some(binance())), Ok(()));
    assert_eq!(rule.admits(StoreKindId::Trade, None), Ok(()));
}

/// A closed provider is refused whatever the kind, a venue's own data (alpaca) and a provider that is no venue
/// (tardis) alike; a feed is never a provider, so a text read is judged by its kind alone.
#[test]
fn a_closed_provider_is_refused_whatever_the_kind() {
    let rule = DataRule::parse(CLOUD).expect("reads");
    let alpaca = SeriesOrigin::venue(Venue::Alpaca);
    let tardis = SeriesOrigin::Data(DataProvider::Tardis);
    for (kind, origin, provider) in [
        (StoreKindId::Bar, alpaca, DataProvider::Venue(Venue::Alpaca)),
        (StoreKindId::Quote, alpaca, DataProvider::Venue(Venue::Alpaca)),
        (StoreKindId::Trade, tardis, DataProvider::Tardis),
    ] {
        let refused = rule.admits(kind, Some(origin)).expect_err("closed");
        assert_eq!(refused, RefusalDataRule::ProviderClosed { provider, kind });
    }
    let news = Feed::from_word("news").map(SeriesOrigin::Feed);
    assert_eq!(rule.admits(StoreKindId::Text, news), Ok(()));
    let closed_text = DataRule::parse("text").expect("reads");
    assert!(closed_text.admits(StoreKindId::Text, news).is_err());
}

/// Typed fields write the words the text fields wrote, render back from their error alone, and cross a process seam
/// whole in the serde form (`vike_data::HistoryStoreError::Rule`'s).
#[test]
fn a_refusal_keeps_its_words_and_crosses_a_seam_whole() {
    let rule = DataRule::parse(CLOUD).expect("reads");
    let alpaca = rule.admits(StoreKindId::Bar, Some(SeriesOrigin::venue(Venue::Alpaca)));
    let closed = alpaca.expect_err("closed");
    assert_eq!(
        closed.to_string(),
        "this connection may not read data kept under `alpaca` (a `bar` read): this box closes that provider to \
         its role (`config.backtester_closed_data`), and nothing was read"
    );
    let fills = rule.admits(StoreKindId::ExecFill, None).expect_err("closed");
    assert!(
        fills.to_string().starts_with("this connection may not read `exec_fill` data"),
        "{fills}"
    );
    for refused in [closed, fills] {
        assert!(
            refused.checked_error().is_some(),
            "its error renders back to its words: {refused}"
        );
        let json = serde_json::to_string(&refused).expect("writes");
        assert_eq!(serde_json::from_str::<RefusalDataRule>(&json).expect("reads back"), refused);
    }
}
