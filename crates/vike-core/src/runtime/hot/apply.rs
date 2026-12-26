//! HOT: whether a request is a member of an OTO/OCO group (`has_contingency_links`), asked by the lowering of
//! an order that is not plain and by every leg of a linked group. The role's contract:
//! `crates/vike-core/src/runtime/apply.rs`; its doors: `crates/vike-core/src/runtime/cold/apply.rs`.

use super::*;

/// Does this request's reserved contingency slots declare it a member of an OTO/OCO group? Plain
/// orders (the byte-identical path) answer `false` and are never entered into the contingency book.
/// The `build_bracket` lowering stamps `contingency_type = "OTO"` on the entry and
/// `parent_order_id`/`linked_order_ids` on the exits — any of the three marks a leg.
///
/// How often: up to twice per order of the general lowering (`lower_submit_as` with neither `DRAINED` nor `PLAIN`: a
/// fired stop's, an operator's), in a backtest and live; once per leg of a batch or a linked group and per order held
/// for its release.
pub(in crate::runtime) fn has_contingency_links(req: &OrderRequest) -> bool {
    req.parent_order_id.is_some()
        || !req.linked_order_ids.is_empty()
        || req.contingency_type.is_some()
}
