use super::*;
use crate::ProfileRun;

/// A run part of `exchange` lines, loaded through the one loader.
fn load(exchange: &str) -> Result<ProfileRun, String> {
    ProfileRun::from_toml_str(&format!("[exchange]\n{exchange}\n")).map_err(|e| e.to_string())
}

/// Every accepted key is a scalar the real parser types, so the writer can lower a flag to it.
#[test]
fn every_accepted_key_has_a_shape() {
    for key in PAPER_EXCHANGE_KEYS {
        assert!(exchange_key_kind(key).is_some(), "`{key}` names no scalar of [exchange]");
    }
    assert_eq!(exchange_key_kind("volume_limit"), Some(RiskKeyKind::Float));
    assert_eq!(exchange_key_kind("in_bar.path_walk"), Some(RiskKeyKind::Boolean));
    assert_eq!(exchange_key_kind("order_latency_ms"), Some(RiskKeyKind::Integer));
    assert_eq!(exchange_key_kind("quotes.maker"), Some(RiskKeyKind::Boolean));
    assert_eq!(exchange_key_kind("fill_model"), Some(RiskKeyKind::Text));
    assert_eq!(exchange_key_kind("queue_model"), Some(RiskKeyKind::Text));
    assert_eq!(exchange_key_kind("queue_seed_depth"), Some(RiskKeyKind::Float));
    assert_eq!(exchange_key_kind("no_such_key"), None);
}

/// Every accepted key loads and reaches the profile; no `[exchange]` at all is every key at its default.
#[test]
fn an_accepted_key_loads() {
    let p = load("volume_limit = 0.25").expect("an accepted key loads");
    assert_eq!(p.exchange.volume_limit, Some(0.25));
    let walked = load("[exchange.in_bar]\npath_walk = true").expect("the path walk loads");
    assert!(walked.exchange.in_bar.is_some_and(|r| r.path_walk));
    let late = load("order_latency_ms = 50\nfill_latency_ms = 20").expect("the latencies load");
    assert_eq!((late.exchange.order_latency_ms, late.exchange.fill_latency_ms), (50, 20));
    let maker = load("[exchange.quotes]\nmaker = true").expect("the maker law loads");
    assert!(maker.exchange.quotes.is_some_and(|q| q.maker));
    assert!(load("[exchange.quotes]\noptimistic = true").is_err(), "the old name is no alias");
    let book =
        load("fill_model = \"L2Book\"\nqueue_model = \"prob_power:2\"\nqueue_seed_depth = 5.0")
            .expect("the book options load");
    assert_eq!(book.exchange.book_walk(), Ok(true));
    assert_eq!(
        book.exchange.queue_model_word(),
        Ok(Some(vike_model::ProfileExchangeQueueModel::ProbPower(2.0)))
    );
    let none = ProfileRun::from_toml_str("").expect("an empty run part loads");
    assert_eq!(none.exchange, vike_model::ProfileExchange::default());
}

/// **Every key the paper book does not do is refused BY NAME**, whatever its value, and so is an
/// in-bar rule it does not do; a key written at its default asks for nothing and loads.
#[test]
fn a_key_the_paper_book_does_not_do_is_refused_by_name() {
    for (line, key) in [
        ("cash_gate = true", "cash_gate"),
        ("queue_min_hold_ms = 2000", "queue_min_hold_ms"),
        ("session_gate = true", "session_gate"),
        ("snap_to_properties = true", "snap_to_properties"),
        ("emulator_release_stops = true", "emulator_release_stops"),
        ("[exchange.in_bar]\ncommitted_stops = true", "in_bar.committed_stops"),
    ] {
        let err = load(line).expect_err(line);
        assert!(
            err.contains(&format!("`exchange.{key}`: the paper book does not do `{key}` yet")),
            "{line}: {err}"
        );
    }
    let fill_at_close = load("[exchange.in_bar]\nfill_at_close = true").expect_err("refused");
    assert!(fill_at_close.contains("STRATEGY FILE"), "{fill_at_close}");
    load("cash_gate = false").expect("a key at its default states nothing");
}

/// `volume_limit` takes the backtest's range, (0, 1].
#[test]
fn the_volume_limit_takes_a_share_in_range() {
    for ok in ["0.01", "1.0"] {
        load(&format!("volume_limit = {ok}")).expect(ok);
    }
    for bad in ["0.0", "-0.5", "1.5", "inf", "nan"] {
        let err = load(&format!("volume_limit = {bad}")).expect_err(bad);
        assert!(err.contains("`exchange.volume_limit` must be a share"), "{bad}: {err}");
    }
}

/// A value an accepted key cannot take is refused naming the key: a negative latency, a seed depth below 0 or with no
/// queue model to seed, and a word the one grammar refuses (the backtest's words).
#[test]
fn a_value_an_accepted_key_cannot_take_is_refused_naming_it() {
    for (line, words) in [
        ("order_latency_ms = -1", "`exchange.order_latency_ms` must be 0 or more"),
        ("fill_latency_ms = -5", "`exchange.fill_latency_ms` must be 0 or more"),
        (
            "queue_model = \"risk_averse\"\nqueue_seed_depth = -1.0",
            "`exchange.queue_seed_depth` must be",
        ),
        ("queue_seed_depth = 3.0", "seeds the queue of `exchange.queue_model`"),
        ("fill_model = \"l2_book\"", "`exchange.fill_model = \"l2_book\"` is no fill model"),
        ("queue_model = \"fifo\"", "`exchange.queue_model = \"fifo\"` is no queue model"),
        ("queue_model = \"prob_power:x\"", "the exponent after `:` is no number"),
        ("queue_model = \"risk_adverse\"", "is spelled \"risk_averse\" now"),
    ] {
        let err = load(line).expect_err(line);
        assert!(err.contains(words), "{line}: {err}");
    }
}
