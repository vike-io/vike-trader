//! What a vector run's record holds beside the kernel's numbers ([`finish`]): the stamp of each equity point, so the
//! report can align a benchmark to it (`crate::run::dispatch`'s `benchmark`), and the closed-trade block a profile
//! asks for (`report.closed_trades_statistics`, its default).
//!
//! The block is the kernel's FILLS (`vike_backtest_vectorized::VectorBacktestEngine::run_sized`'s, kept only for a
//! run that keeps the block) booked by the one fold a run on the core books its own by
//! (`crate::run::core_route::record::closed_block`), so the two routes cannot book it apart; its trade LIST is kept or
//! left out after the run by the one rule every report's is (`crate::run::report::stamp_run_report`,
//! `[report] closed_trades_list`). A search's point and a combinatorial path's group keep no fills (`super::run`'s
//! `block`): such a record has no block, and says so in a line of its own ([`NoteBacktestData::VectorNoClosedTrades`])
//! rather than leave the key read by nothing.

use vike_analytics::TradingRecord;
use vike_analytics::record::DataWarning;
use vike_marketdata::{Bar, Symbol};
use vike_model::{ContractValue, Fill};
use vike_simulator::StrategyEngineConfig;

use crate::run::core_route::record::closed_block;
use crate::run::data_notes::NoteBacktestData;
use crate::run::profile::ProfileBacktest;

/// `record` (the kernel's, over `slot`'s `bars`, whose opens are `opens`) as the run reports it (the module doc):
/// `fills` are the kernel's, `Some` exactly when the run keeps the block `params` (its resolved configuration) asks
/// for.
pub(crate) fn finish(
    record: &mut TradingRecord,
    profile: &ProfileBacktest,
    params: &StrategyEngineConfig,
    (slot, bars): (&str, &[Bar]),
    opens: &[i64],
    fills: Option<&[Fill]>,
) {
    // one equity point a bar, stamped at the bar's open, as an event run's curve is
    if record.equity_timestamp.is_empty() && record.equity_curve.len() == bars.len() {
        record.equity_timestamp = opens.to_vec();
    }
    match (params.closed_trades, fills) {
        (Some(terms), Some(fills)) => {
            // the kernel's one contract value, the account's multiplier (`knobs` refuses every other)
            let base = ContractValue::linear(profile.account.multiplier);
            let slots = [(Symbol::new(slot), bars)];
            let (conversions, as_stated) =
                (&params.conversions, params.commission_in_account_currency);
            let block =
                closed_block(fills, &slots, opens, profile, terms, base, conversions, as_stated);
            record.closed_trades = Some(block);
        }
        // asked for, by a run whose answer carries no block (a search's point, a combinatorial path's group)
        (Some(_), None) => {
            record.data_warnings.push(DataWarning::of(&NoteBacktestData::VectorNoClosedTrades));
        }
        (None, _) => {}
    }
}
