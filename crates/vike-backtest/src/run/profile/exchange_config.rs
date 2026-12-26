//! The `[exchange]` section at the harness's edge: the table is `vike_model::ProfileExchange` (decision 0327: ONE
//! type, which the daemon's run part reads too), and this module converts it to what the simulator takes: the
//! queue and fill model words to their kinds ([`queue_model_kind`], [`fill_model_kind`]), the in-bar rules and
//! the quote law resolved with the strategy file's header ([`in_bar_rules`], [`quotes_maker`]).

use vike_fills::queue_model::QueueModelKind;
use vike_model::{InBarRules, ProfileExchange, ProfileExchangeQuotes, ProfileExchangeWordError};
use vike_simulator::FillModelKind;

use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;

/// [`ProfileExchange::quotes`] resolved for a run of `strategy`: what the profile states, else what the
/// strategy file's header declares (`StrategySource::quotes_maker`; off where no file was
/// read). The second answer says the profile stated it. `strategy` is the run's law table
/// (`ProfileBacktest::law_strategy`: a portfolio's mounts agree on it, `ProfileBacktest::mount_laws`).
pub(crate) fn quotes_maker(
    quotes: Option<ProfileExchangeQuotes>,
    strategy: Option<&super::ProfileStrategy>,
) -> (bool, bool) {
    let source = strategy.and_then(|s| s.source.as_ref());
    match quotes {
        Some(q) => (q.maker, true),
        None => (source.is_some_and(|s| s.quotes_maker), false),
    }
}

/// [`ProfileExchange::in_bar`] resolved for a run of `strategy`: the profile's rules, with
/// [`InBarRules::fill_at_close`] on where the profile states it (the override, the field's doc) or the
/// strategy file's header declares `fill = "close"` (`StrategySource::fill_at_close`; never where no
/// file was read). The second answer says the header alone turned it on. Every lane takes it: the bar
/// lane walks the close at the head of the next step, the shared-cash lane admits there
/// (`vike_simulator`'s `fill_step_gated_at_close`), and a tick replay places no bar order (`on_bar` does not
/// fire there), so it has nothing to apply it to. `strategy` is the run's law table, as
/// [`quotes_maker`]'.
pub(crate) fn in_bar_rules(
    in_bar: Option<InBarRules>,
    strategy: Option<&super::ProfileStrategy>,
) -> (InBarRules, bool) {
    let mut rules = in_bar.unwrap_or_default();
    let by_header = !rules.fill_at_close
        && strategy.and_then(|s| s.source.as_ref()).is_some_and(|s| s.fill_at_close);
    rules.fill_at_close |= by_header;
    (rules, by_header)
}

/// Resolve the optional [`ProfileExchange::queue_model`] string to a [`QueueModelKind`] for the tick queue
/// lane. `None` (absent) ⇒ the frozen simple-crossing fill. Case-insensitive; `"prob_power:N"`
/// carries the power exponent (`"prob_power"` alone ⇒ `N = 1`). An unrecognized value is a
/// fail-fast [`HarnessError::Validation`], never a silent fallback. The word's grammar is
/// [`ProfileExchange::queue_model_word`], the one the daemon's run part reads too (decision 0327).
pub(crate) fn queue_model_kind(
    exchange: &ProfileExchange,
) -> Result<Option<QueueModelKind>, HarnessError> {
    let word = exchange.queue_model_word().map_err(|refused| {
        HarnessError::from(match refused {
            ProfileExchangeWordError::QueuePowerNotANumber { tail } => {
                RefusalBacktestProfile::ExchangeQueueModelPowerNotANumber { tail }
            }
            // The misspelling the profile word had until 2026-11 is refused with its new spelling.
            ProfileExchangeWordError::QueueRiskAverseRespelled { old } => {
                RefusalBacktestProfile::ExchangeQueueModelRiskAverseRespelled { old }
            }
            ProfileExchangeWordError::QueueUnknown { other } => {
                RefusalBacktestProfile::ExchangeQueueModelUnknown { other }
            }
        })
    })?;
    Ok(word.map(QueueModelKind::from))
}

/// Resolve the optional [`ProfileExchange::fill_model`] string to the tick-lane [`FillModelKind`].
/// `None` (absent) ⇒ the default L1 spread-crossing [`FillModelKind::Tick`]. Case-insensitive
/// (trimmed), mirroring [`queue_model_kind`]. An unrecognized value is a fail-fast
/// [`HarnessError::Validation`] naming the valid set, never a silent fallback — the old
/// "absent / any other value ⇒ `Tick`" lenience meant a typo (`"L2_Book"`, `"l2_book"`)
/// quietly selected the optimistic L1 model and undid the depth-cap realism knob (#819).
pub(crate) fn fill_model_kind(exchange: &ProfileExchange) -> Result<FillModelKind, HarnessError> {
    match exchange.book_walk() {
        Ok(true) => Ok(FillModelKind::L2Book),
        Ok(false) => Ok(FillModelKind::Tick),
        Err(other) => {
            Err(HarnessError::from(RefusalBacktestProfile::ExchangeFillModelUnknown { other }))
        }
    }
}
