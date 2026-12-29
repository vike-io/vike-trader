//! **Every aster order refusal renders back to its words** (decision 0319) and **declares the outcome the catalog id
//! beside it said** (`vike_bridge_core::error_table::outcome_of_refusal_id`): with the id no longer written beside an
//! `error`, the error alone says whether the order may be live.

use super::*;

#[test]
fn every_order_refusal_renders_back_to_its_old_words() {
    for words in ["ETHUSDT.P", "", "{label} is {not} a hole", "ЗАКАЗ ❌", "a\"b\nc"] {
        let refusal = RefusalAsterOrder::NoGrid { label: words.to_string() };
        assert!(refusal.checked_error().is_some(), "{refusal:?} does not render back");
        assert_eq!(
            refusal.to_string(),
            format!(
                "aster: cannot sign {words:?}: exchangeInfo has no usable grid for it (unknown symbol, or the \
                 venue was unreachable); the order was not sent"
            )
        );
    }
}

/// One row per producer pair, as binance's `each_order_refusal_declares_the_outcome_its_id_said`.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalAsterOrderId as Id;
    use vike_model::RefusalOrderId as Was;
    // a per-symbol client factory's failure: the router's submit (`refused`), modify (`modify_not_sent`) and cancel
    // (`cancel_rejected_by`, coded `0`) all said `order.not_sent`
    let rows = [(Id::NoGrid, Was::NotSent)].map(|(id, was)| (id.word(), id.failure_outcome(), was));
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
