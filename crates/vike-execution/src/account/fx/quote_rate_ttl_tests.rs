//! The fx book's quote-rate window (`Account::set_quote_rate_ttl_ms`): each of the book's six staleness verdicts
//! moves with it, and an account that never sets it judges at `DEFAULT_QUOTE_RATE_TTL_MS`, as every live and paper
//! engine does.

use vike_model::Venue;

use super::*;
use crate::DEFAULT_QUOTE_RATE_TTL_MS;
use crate::account::BalanceMode;

const T0: i64 = 1_000_000;
/// Shorter than the default, as a history core's window is (two of its pair's intervals).
const WINDOW: i64 = 10_000;
/// Past [`WINDOW`], inside the default.
const PAST: i64 = T0 + WINDOW + 1;
const RATE: f64 = 1.0 / 150.0;

fn code(word: &str) -> Asset {
    vike_model::currency_asset(word).expect("a currency code")
}

fn usdjpy() -> Symbol {
    Symbol::from("USDJPY")
}

/// A USD account holding USDJPY at [`RATE`] as of [`T0`], judging at `window` (`None`: never set).
fn rated(window: Option<i64>) -> Account {
    let mut a = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    a.admit_quoted(usdjpy(), code("JPY"), None, Some((RATE, T0)), code("USD"), T0)
        .expect("a fresh rate is admitted");
    if let Some(ms) = window {
        a.set_quote_rate_ttl_ms(ms).expect("the book holds USDJPY");
    }
    a
}

/// The window lives in the fx book: an account that quotes nothing foreign has none to set, and the book its first
/// foreign symbol opens starts at the constant.
#[test]
fn an_account_with_no_foreign_quote_has_no_window_to_set() {
    let mut a = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    assert_eq!(a.set_quote_rate_ttl_ms(WINDOW), Err("no-foreign-quote"));
    a.admit_quoted(usdjpy(), code("JPY"), None, Some((RATE, T0)), code("USD"), T0)
        .expect("a fresh rate is admitted");
    assert!(!a.quote_leg(usdjpy(), PAST).1, "the refused set left the constant");
}

fn offer(a: &mut Account, rate: f64, as_of_ms: i64, now_ms: i64) -> Result<(), &'static str> {
    a.admit_quoted(usdjpy(), code("JPY"), None, Some((rate, as_of_ms)), code("USD"), now_ms)
}

/// `unreliable_at`: the gate's leg and the published table's row.
#[test]
fn the_gates_leg_and_the_published_row_go_stale_past_the_window() {
    let (default, short) = (rated(None), rated(Some(WINDOW)));
    assert!(!default.quote_leg(usdjpy(), PAST).1);
    assert!(!short.quote_leg(usdjpy(), T0 + WINDOW).1, "exactly the window is fresh");
    assert!(short.quote_leg(usdjpy(), PAST).1);
    assert!(!default.quote_rate_table(PAST).1[0].stale);
    assert!(short.quote_rate_table(PAST).1[0].stale);
}

/// `quote_rate_flips_after`: the next instant a fresh row turns stale.
#[test]
fn the_next_flip_is_one_past_the_window() {
    assert_eq!(rated(None).quote_rate_flips_after(T0), Some(T0 + DEFAULT_QUOTE_RATE_TTL_MS + 1));
    assert_eq!(rated(Some(WINDOW)).quote_rate_flips_after(T0), Some(T0 + WINDOW + 1));
}

/// `admit_quoted`: a rate already older than the window when it arrives is refused.
#[test]
fn an_arrival_older_than_the_window_is_refused_stale() {
    assert_eq!(offer(&mut rated(None), RATE, T0, PAST), Ok(()));
    assert_eq!(offer(&mut rated(Some(WINDOW)), RATE, T0, PAST), Err("quote-rate-stale"));
}

/// `AccountLedgerFxPendingRate::expired`: a refused jump confirms the same rate offered again only while its memory
/// is no older than the window.
#[test]
fn a_jump_memory_lives_as_long_as_the_window() {
    let jump = RATE * 3.0; // past `MAX_QUOTE_RATE_STEP`
    let confirm = |mut a: Account| {
        assert_eq!(offer(&mut a, jump, T0 + 1_000, T0 + 1_000), Err("quote-rate-jump"));
        let again = T0 + 1_000 + WINDOW + 1;
        offer(&mut a, jump, again, again)
    };
    assert_eq!(confirm(rated(None)), Ok(()), "the default still holds the memory");
    assert_eq!(confirm(rated(Some(WINDOW))), Err("quote-rate-jump"), "the memory expired");
}

/// `note_rate_used`: an amount booked at a rate already older than the window when it happened is flagged.
#[test]
fn an_amount_booked_past_the_window_is_flagged() {
    for (window, flagged) in [(None, 0), (Some(WINDOW), 1)] {
        let mut a = rated(window);
        let booked = a.fx_stated(usdjpy(), Some(code("JPY")), 150.0, PAST, "funding");
        assert!(matches!(booked, AccountLedgerFxBooking::Converted(_)), "{window:?}");
        assert_eq!(a.commissions_at_stale_rate(), flagged, "{window:?}");
    }
}

/// `clamp_future_rates`: a restored stamp from the future is set to one past the window.
#[test]
fn a_restored_future_stamp_is_aged_past_the_window() {
    let clamped = |mut a: Account| {
        let book = a.fx.as_mut().expect("a book");
        book.rates.get_mut(&code("JPY")).expect("a row").as_of_ms = T0 + 60_000;
        a.clamp_future_rates(T0);
        a.quote_rate_table(T0).1[0].as_of_ms
    };
    assert_eq!(clamped(rated(None)), T0 - DEFAULT_QUOTE_RATE_TTL_MS - 1);
    assert_eq!(clamped(rated(Some(WINDOW))), T0 - WINDOW - 1);
}
