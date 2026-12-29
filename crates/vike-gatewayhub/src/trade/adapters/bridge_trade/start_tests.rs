//! A declared leg's facts asked within the start's one deadline (`leg_facts_within`): a `Busy` lookup is asked again
//! while the deadline has not passed, and one still busy past it is a transient refusal, asked again on the backoff.

use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{SymbolPropertiesRefusal, SymbolPropertiesRefusalCode};
use vike_model::{ArmingBlock, Venue};

use super::leg_facts_within;
use crate::refusals::RefusalGatewayhubGridStart;

fn busy() -> SymbolPropertiesRefusal {
    SymbolPropertiesRefusal {
        code: SymbolPropertiesRefusalCode::Busy,
        reason: "binance: the lookup slots are full".to_string(),
        refusal_id: None,
    }
}

/// **Busy twice, then an answer, all within the deadline**: the leg is asked three times and starts on the answer.
#[test]
fn a_busy_lookup_is_asked_again_until_it_answers_within_the_deadline() {
    let mut asked = 0;
    let answer = leg_facts_within(
        "BTCUSDT",
        Venue::Binance,
        Instant::now() + Duration::from_secs(10),
        || {
            asked += 1;
            if asked <= 2 { Err(busy()) } else { Ok(asked) }
        },
    );
    assert_eq!(answer, Ok(3), "the third ask answers");
}

/// **Still busy as the deadline nears**: the ask stops before a wait would run past the deadline, and the leg's
/// refusal is transient (`leg_facts_not_now`), so the tradehub asks the account again on its backoff.
#[test]
fn a_lookup_still_busy_past_the_deadline_is_a_transient_refusal() {
    let mut asked = 0;
    let deadline = Instant::now() + Duration::from_millis(600);
    let refusal = leg_facts_within("BTCUSDT", Venue::Binance, deadline, || {
        asked += 1;
        Err::<(), _>(busy())
    })
    .expect_err("never answered");
    // One wait (500 ms) ends before the 600 ms deadline; a second would not, so it is never begun.
    assert_eq!(asked, 2, "asked again only while a wait still ends before the deadline");
    let RefusalGatewayhubGridStart::LegFactsNotNow { leg, .. } = &refusal else {
        panic!("a transient refusal: {refusal:?}");
    };
    assert_eq!(leg, "BTCUSDT");
    assert_eq!(refusal.start_block(), ArmingBlock::VenueUnreachable, "asked again on the backoff");
}
