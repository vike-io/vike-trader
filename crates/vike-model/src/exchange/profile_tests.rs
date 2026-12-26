use crate::{InBarRules, ProfileExchange, ProfileExchangeQuotes};

/// A table that states nothing reports nothing, and each stated key is reported by its dotted path: a present
/// option, a switch that is on, a number off its default, each in-bar rule that is on.
#[test]
fn stated_keys_name_what_the_table_states_and_nothing_else() {
    assert!(ProfileExchange::default().stated_keys().is_empty());
    let empty_rules = ProfileExchange { in_bar: Some(InBarRules::default()), ..Default::default() };
    assert!(empty_rules.stated_keys().is_empty(), "a rule written false asks for the default");
    let stated = ProfileExchange {
        volume_limit: Some(0.1),
        cash_gate: true,
        order_latency_ms: 5,
        quotes: Some(ProfileExchangeQuotes { maker: false }),
        in_bar: Some(InBarRules { path_walk: true, committed_stops: true, ..Default::default() }),
        ..Default::default()
    };
    assert_eq!(
        stated.stated_keys(),
        [
            "order_latency_ms",
            "cash_gate",
            "volume_limit",
            "quotes.maker",
            "in_bar.path_walk",
            "in_bar.committed_stops"
        ]
    );
}

/// The table reads its keys from a document, as both its readers parse it, and refuses one it does not have.
#[test]
fn the_table_reads_its_keys_and_refuses_an_unknown_one() {
    let read: ProfileExchange =
        serde_json::from_str(r#"{"volume_limit": 0.25, "in_bar": {"path_walk": true}}"#).unwrap();
    assert_eq!(read.stated_keys(), ["volume_limit", "in_bar.path_walk"]);
    assert!(serde_json::from_str::<ProfileExchange>(r#"{"volume_limt": 0.25}"#).is_err());
}

/// The two words' one grammar: each queue model word and its spellings, an exponent, the respelled word and an
/// unknown one refused; `l2book` the one fill model word, any case, a typo refused.
#[test]
fn the_words_read_by_their_one_grammar() {
    use crate::{ProfileExchangeQueueModel as Q, ProfileExchangeWordError as E};
    let queue = |w: &str| {
        ProfileExchange { queue_model: Some(w.to_string()), ..Default::default() }
            .queue_model_word()
    };
    assert_eq!(ProfileExchange::default().queue_model_word(), Ok(None));
    assert_eq!(queue(" Risk_Averse "), Ok(Some(Q::RiskAverse)));
    assert_eq!(queue("conservative"), Ok(Some(Q::RiskAverse)));
    assert_eq!(queue("prob_power"), Ok(Some(Q::ProbPower(1.0))));
    assert_eq!(queue("prob_power:2.5"), Ok(Some(Q::ProbPower(2.5))));
    assert_eq!(queue("prob_log"), Ok(Some(Q::ProbLog)));
    assert_eq!(queue("prob_power:x"), Err(E::QueuePowerNotANumber { tail: "x".into() }));
    assert_eq!(
        queue("risk_adverse"),
        Err(E::QueueRiskAverseRespelled { old: "risk_adverse".into() })
    );
    assert_eq!(queue("fifo"), Err(E::QueueUnknown { other: "fifo".into() }));
    let walk = |w: &str| {
        ProfileExchange { fill_model: Some(w.to_string()), ..Default::default() }.book_walk()
    };
    assert_eq!(ProfileExchange::default().book_walk(), Ok(false));
    assert_eq!(walk(" L2Book "), Ok(true));
    assert_eq!(walk("l2_book"), Err("l2_book".to_string()));
}
