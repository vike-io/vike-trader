//! Order vocabulary: the request an order is, its client id, how it triggers and fills against a
//! bar, whether HALT admits it, why a cancel is issued, the order under management (`record.rs`:
//! `OrderStatus` and the `OrderRecord` state machine), an order a gate dropped (`drop.rs`: `OrderDrop`), and
//! the order a strategy places through the portable order seam (`placement.rs`: `OrderPlacement`, with its one
//! translation into a request's terms), why an order was refused (`refusals.rs`: the gate's `RefusalOrderDenial` words
//! and the `RefusalOrder` families, with their catalog ids), and what the OMS states about one execution (`execution_report.rs`:
//! `ExecutionReport`, whose names are this module's), and the order-write verbs the core accepts (`intent.rs`:
//! `OrderIntent` and the arm payloads, with the order-verb safety rules over them in `intent_rules.rs`), and what the
//! core says about a linked group it was handed (`group_note.rs`: `OrderGroupNote`, the typed twin of its ring line). The venue
//! reports reconcile reads back are `crate::venues`' (what a venue tells us).
//!
//! A module directory rather than a crate, for `docs/decisions/0003-vike-model-splits-by-module.md`'s
//! reason: the order vocabulary is named by the journaled command lane, so it cannot leave this crate.

// Its one name, `OrderCancelIntent`, is spelled from the crate root.
pub(crate) mod cancel;
pub mod client_id;
// The refusals of an order client id or an account a command names (`RefusalOrderClientId`, `RefusalOrderAccount`),
// spelled from the crate root.
pub(crate) mod command_refusals;
// Its names are spelled from the crate root (`vike_model::OrderDrop`, `vike_model::RefusalOrderDrop`).
pub(crate) mod drop;
mod execution_report;
pub use execution_report::{
    ExecutionOwnership, ExecutionReport, ExecutionReportCommissionCorrection, ExecutionReportFill,
    ExecutionReportOrder,
};
pub mod fill_trigger;
// Its names (`OrderGroupNote` and its parts) are spelled from the crate root.
pub(crate) mod group_note;
pub mod halt_admit;
// The order-write vocabulary (`OrderIntent` and the arm payloads), spelled from the crate root (decision 0311).
pub(crate) mod intent;
// The verb tables of the order-verb safety rules: inherent methods of `OrderIntent`, named through it.
mod intent_rules;
pub mod order;
pub mod own_order;
pub mod record;
// Its one name, `OrderSide`, is spelled from the crate root.
pub(crate) mod order_side;
// Its one name, `OrderPlacement`, is spelled from the crate root.
pub(crate) mod placement;
// The order refusal vocabulary (`RefusalOrderDenial`, `RefusalOrder` and their ids), spelled from the crate root.
pub(crate) mod refusals;
pub(crate) mod strategy_id;
// Its one name, `OrderVenueId`, is spelled from the crate root.
pub(crate) mod venue_id;
