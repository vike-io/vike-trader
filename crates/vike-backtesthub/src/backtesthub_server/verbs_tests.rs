//! A run's refusal keeps the id of a typed refusal below it: a data rule's refusal of a read
//! (`vike_data::HistoryStoreError::Rule`, through `vike_backtest::HarnessError::DataRefused`) is the run's refusal under
//! the rule's own id, in the words the run answered before.

use vike_backtest::HarnessError;
use vike_backtesthub_client::refusals::RefusalBacktesthubRun;
use vike_data::HistoryStoreError;
use vike_model::{DataRule, SeriesOrigin, StoreKindId, Venue};

use super::harness;

/// A bar read the rule refused is the run's refusal under `data.rule.provider_closed`, its words byte for byte the
/// ones a refusal flattened into text answered; a store failure with no id keeps the run's own.
#[test]
fn a_rule_refused_read_is_the_runs_refusal_under_the_rules_id() {
    let rule = DataRule::parse("alpaca").expect("the row reads");
    let alpaca = SeriesOrigin::venue(Venue::Alpaca);
    let refused = rule.admits(StoreKindId::Bar, Some(alpaca)).expect_err("closed");
    let flattened = HistoryStoreError::Query(refused.rendered());
    let store = HistoryStoreError::Rule(refused);
    let e = HarnessError::store_read(&store, store.to_string());
    assert!(matches!(e, HarnessError::DataRefused { .. }), "{e:?}");
    assert_eq!(e.to_string(), HarnessError::Data(flattened.to_string()).to_string());
    let run = RefusalBacktesthubRun::Failed { refusal: harness(&e) };
    assert_eq!(run.shown_id(), "data.rule.provider_closed");
    assert_eq!(run.to_string(), e.to_string(), "the words the run answered before");

    let failed = HistoryStoreError::Query("the store went away".into());
    let words = HarnessError::store_read(&failed, failed.to_string());
    assert!(matches!(words, HarnessError::Data(_)), "{words:?}");
    let run = RefusalBacktesthubRun::Failed { refusal: harness(&words) };
    assert_eq!(run.shown_id(), "backtest.run.failed");
}
