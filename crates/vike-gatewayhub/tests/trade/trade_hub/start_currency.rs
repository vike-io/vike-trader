//! What a start reply carries of the venue (its currency, its native time release) and when a missed currency is asked again.

use super::*;

/// **The account's currency rides the start reply** (decision 0183, item 1): the lane's answer is in
/// `AdapterReply::Running::account_currency`, and a lane that states none leaves it absent (the engine keeps its label).
#[test]
fn the_start_reply_carries_the_currency_the_venue_states() {
    let plain = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&plain, hub_config());
    assert_eq!(
        crate::reply_currency(start(&open(&hub, "tradehub-1").lease)),
        None,
        "no currency stated: none"
    );

    let lane = TradeLaneScript::new(&["binance"]).with_account_currency("binance", "USD");
    let hub = hub_with(&lane, hub_config());
    assert_eq!(
        crate::reply_currency(start(&open(&hub, "tradehub-1").lease)),
        Some(vike_model::Asset::USD)
    );
}

/// **A venue that holds a time-only release itself rides the start reply** (decision 0267's 2.6): the lane's answer
/// is in `AdapterReply::Running::native_time_release`, a lane that says nothing answers `false` (the core holds every
/// release), and the same start answered from the RUNNING adapter asks the lane afresh (a restore stored `false`).
#[test]
fn the_start_reply_carries_the_venues_native_time_release() {
    let native = |reply: AdapterReply| match reply {
        AdapterReply::Running { native_time_release, .. } => native_time_release,
        other => panic!("{other:?}"),
    };
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    assert!(!native(start(&first.lease)), "a lane that says nothing: false");
    first.lease.close();
    first.lease.finish();
    let _ = lane.clone().with_native_time_release("binance");
    let second = open(&hub, "tradehub-1");
    assert!(native(start(&second.lease)), "the running adapter's reply asks the lane afresh");
    assert_eq!(lane.starts(), 1, "the same start did not start a second adapter");
}

/// **A missed account currency is not kept for the adapter's life**: the first ask came back empty (a stalled
/// host, a dropped packet), and the node would refuse every symbol quoted in another currency until the daemon
/// restarted. The same start answered from the RUNNING adapter asks the lane again, but never sooner than the
/// lane's retry window after the last ask (a flapping link is not a flood of venue sessions); an answer is then
/// kept in the adapter's reply, so the starts after it ask nothing more.
#[test]
fn a_missed_account_currency_is_asked_again_at_a_later_start_and_not_cached_for_the_adapters_life()
{
    // Long enough that the in-window start below cannot fall outside it on a loaded machine.
    let retry = Duration::from_secs(2);
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { account_currency_retry_after: retry, ..hub_config() });
    let first = open(&hub, "tradehub-1");
    assert_eq!(crate::reply_currency(start(&first.lease)), None, "the first ask missed");
    assert_eq!(lane.account_currency_asks(), 1);
    first.lease.close();
    first.lease.finish();

    // The venue recovers. A start INSIDE the window asks nothing and is answered as before.
    let _ = lane.clone().with_account_currency("binance", "USD");
    let second = open(&hub, "tradehub-1");
    assert_eq!(
        crate::reply_currency(start(&second.lease)),
        None,
        "inside the retry window: not asked"
    );
    assert_eq!(lane.account_currency_asks(), 1);
    second.lease.close();
    second.lease.finish();

    // After the window the next start asks again, gets the currency, and the adapter keeps it.
    std::thread::sleep(retry + Duration::from_millis(200));
    let third = open(&hub, "tradehub-1");
    assert_eq!(
        crate::reply_currency(start(&third.lease)),
        Some(vike_model::Asset::USD),
        "healed by the retry"
    );
    assert_eq!(lane.account_currency_asks(), 2);
    third.lease.close();
    third.lease.finish();
    let fourth = open(&hub, "tradehub-1");
    assert_eq!(
        crate::reply_currency(start(&fourth.lease)),
        Some(vike_model::Asset::USD),
        "kept in the adapter's reply"
    );
    assert_eq!(lane.account_currency_asks(), 2, "a currency in hand is never asked again");
    assert_eq!(lane.starts(), 1, "and no start started a second adapter");
}

/// [`start`] with `read_account_currency` as the node sets it, and the currency the reply carries. A different
/// `reads` is a different start (`same_start`), so a test keeps one value for a whole run of repeats.
fn start_reading_currency(
    lease: &Arc<TradeLeaseHold>,
    rid: u64,
    reads: bool,
) -> Option<vike_model::Asset> {
    let (_, reply) = crate::adapter_start(lease, "binance", rid, reads, Duration::from_millis(500));
    crate::reply_currency(reply)
}

/// **A venue whose currency read is BUDGETED (ibkr, ig: `currency_read_is_budgeted`) is re-asked after a first
/// read that missed only by a start that asks for it, and never sooner than the retry window.** The ig branch of
/// the review re-asked at every start; the shared throttle (`account_currency_retry_after`) is now what bounds it, for
/// the venue whose ask costs a login and a read of the account allowance. Inside the window: nothing; after it, one
/// ask (`Some` when the venue recovered); then the answer is kept. The scripted lane stands for either venue.
#[test]
fn a_budgeted_venue_re_asks_a_missed_currency_only_after_the_window() {
    let retry = Duration::from_secs(2);
    let lane = TradeLaneScript::new(&["binance"]).with_budgeted_currency_read("binance");
    let hub = hub_with(&lane, TradeConfig { account_currency_retry_after: retry, ..hub_config() });
    let first = open(&hub, "tradehub-1");
    assert_eq!(start_reading_currency(&first.lease, 7, true), None, "the first read missed");
    assert_eq!(lane.account_currency_asks(), 1);

    // The venue recovers; repeats of the same start INSIDE the window ask nothing, however many.
    let _ = lane.clone().with_account_currency("binance", "USD");
    for rid in 8..11 {
        assert_eq!(start_reading_currency(&first.lease, rid, true), None, "inside the window");
    }
    assert_eq!(
        lane.account_currency_asks(),
        1,
        "a budgeted venue is not re-asked within the window"
    );

    // AFTER the window the next repeat asks once, heals, and the adapter keeps the answer.
    std::thread::sleep(retry + Duration::from_millis(200));
    assert_eq!(start_reading_currency(&first.lease, 11, true), Some(vike_model::Asset::USD));
    assert_eq!(lane.account_currency_asks(), 2);
    assert_eq!(start_reading_currency(&first.lease, 12, true), Some(vike_model::Asset::USD));
    assert_eq!(lane.account_currency_asks(), 2, "a currency in hand is never asked again");
    assert_eq!(lane.starts(), 1, "no repeat started a second adapter");
}

/// **A start that did NOT ask for the currency of a budgeted venue reads nothing, at any later start, however old
/// the first ask** (an ig or ibkr account with no exposure ceiling pays the venue nothing for it).
#[test]
fn a_budgeted_venue_is_never_re_asked_by_a_start_that_did_not_ask() {
    let retry = Duration::from_millis(300);
    let lane = TradeLaneScript::new(&["binance"]).with_budgeted_currency_read("binance");
    let hub = hub_with(&lane, TradeConfig { account_currency_retry_after: retry, ..hub_config() });
    let first = open(&hub, "tradehub-1");
    // (The scripted lane counts the first start's ask whatever the start says; the real one reads only on `reads`.)
    assert_eq!(start_reading_currency(&first.lease, 7, false), None);
    let asks = lane.account_currency_asks();
    let _ = lane.clone().with_account_currency("binance", "USD");
    std::thread::sleep(retry + Duration::from_millis(200));
    for rid in 8..11 {
        assert_eq!(
            start_reading_currency(&first.lease, rid, false),
            None,
            "a start that did not ask"
        );
    }
    assert_eq!(lane.account_currency_asks(), asks, "nothing was read for a start that did not ask");
}

/// **An UNBUDGETED venue (ctrader, dukascopy, oanda: a free read) is re-asked after the window whatever the start
/// says**, because the field is ignored for it: the retry that heals a missed first read still happens.
#[test]
fn an_unbudgeted_venue_is_re_asked_after_the_window_even_by_a_start_that_did_not_ask() {
    let retry = Duration::from_millis(300);
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { account_currency_retry_after: retry, ..hub_config() });
    let first = open(&hub, "tradehub-1");
    assert_eq!(start_reading_currency(&first.lease, 7, false), None, "the first read missed");
    assert_eq!(lane.account_currency_asks(), 1);
    let _ = lane.clone().with_account_currency("binance", "USD");
    std::thread::sleep(retry + Duration::from_millis(200));
    assert_eq!(start_reading_currency(&first.lease, 8, false), Some(vike_model::Asset::USD));
    assert_eq!(lane.account_currency_asks(), 2, "one re-ask healed it");
}

/// A venue that states no currency at all (every non-converting venue) is asked at most once per window by a
/// later start, never per start, and the answer stays absent.
#[test]
fn a_venue_with_no_currency_is_retried_at_most_once_per_window() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    start(&first.lease);
    first.lease.close();
    first.lease.finish();
    for _ in 0..3 {
        let again = open(&hub, "tradehub-1");
        start(&again.lease);
        again.lease.close();
        again.lease.finish();
    }
    assert_eq!(lane.account_currency_asks(), 1, "the default window is thirty seconds");
}
