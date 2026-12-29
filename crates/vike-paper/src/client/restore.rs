//! A journaled resting order rests again at the boot (`ExecutionClient::rest_restored`, decision 0127's amendment of
//! 2026-12-09: a restart never cancels a resting order). A boot's only, so it lives out of the hot `exec.rs`.

use vike_fills::fill_model::trailing_seed;
use vike_model::{OrderRecord, OrderResting, TimeInForce};

use super::ExecutionClientPaper;
use super::combo::RestingCombo;

impl ExecutionClientPaper {
    /// Built as `submit` rests an accepted order, at what is left of it and with NO event: its FSM is already where the
    /// journal left it. A fired stop-limit or limit-if-touched rests as its `Limit` at L, as `judge` left it; a partly
    /// filled market-to-limit as the `Limit` at its fill's price, the one order this book leaves resting partly filled
    /// (`vike_fills::fill_resolution::volume_cap_rest`). A trailing order trails from `mark`, the journaled last price,
    /// as one submitted after it would: the extreme it had ratcheted to is not journaled. The book's fill counter moves
    /// past `last_fill_n`, so a partly filled order's next fill is not minted with an id its journaled fill already
    /// carries. `false` (the boot reports it gone): nothing left of it, a fired trailing limit (its limit is not
    /// journaled), a trailing order with no price to trail from. Links are not read: the core strips them before an
    /// order reaches a book (`crates/vike-core/src/runtime/cold/apply.rs`'s `strip_contingency_links`) and restores its own.
    #[cold]
    #[inline(never)]
    pub(super) fn rest_journaled(
        &mut self,
        rec: &OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        let request = &rec.request;
        let size = request.qty - rec.filled_qty;
        if !(size.is_finite() && size > 1e-12) {
            return false;
        }
        // its next fill id is minted past the ones the restored ledgers hold (`next_trade_id`'s rule)
        self.fill_n = self.fill_n.max(last_fill_n);
        if !request.combo_legs.is_empty() {
            let combo = RestingCombo {
                side: request.side,
                qty: size,
                net_limit: request.price,
                legs: request.combo_legs.clone(),
                placed_after: self.closed_through,
                // its journaled stamp is no take of this book's, as a restored order's (`ids`)
                taken: i64::MIN,
                moment_close: None,
            };
            self.order_n += 1;
            self.combos.edit(&mut self.busy).push((request.order_client_id, combo));
            return true;
        }
        let mut order = OrderResting::from_request(request);
        // an order of a kind sends the bar's pass the kind way, as `submit` does (by the kind it was sent as: one
        // restored already triggered rests as the `Limit` with its adjustment still on it)
        if !matches!(order.kind, vike_model::OrderKind::Market | vike_model::OrderKind::Limit) {
            self.busy |= super::watched::BUSY_KIND_RESTING;
        }
        order.size = size;
        order.reduce_only = request.reduce_only;
        if rec.status == vike_model::OrderStatus::Triggered {
            if order.limit.is_none() {
                return false;
            }
            order.rest_as_limit();
        } else if rec.filled_qty > 0.0
            && matches!(
                order.kind,
                vike_model::OrderKind::MarketToLimit | vike_model::OrderKind::AuctionOpenToLimit
            )
        {
            order.limit = Some(rec.average_fill_price);
            order.rest_as_limit();
        }
        if request.order_type.is_trailing() {
            // the core's law (`trailing_seed`); with no activation and no price above 0 it is not rested
            let last = self.last_bar().map(|b| if order.side > 0 { b.close.0 } else { b.close.1 });
            order.extreme = trailing_seed(order.side, last.or(mark), order.activation);
            if order.extreme.is_none() && order.activation.is_none() {
                return false;
            }
        }
        self.order_n += 1;
        let key = self.order_n;
        order.qid = key;
        // a reduce-only order sends the book's passes the watched way (the law and R33b's sweep), as `submit` does
        if request.reduce_only {
            self.reduce_only_rests = true;
            self.lone_pass_max = 0;
        }
        self.pending.edit(&mut self.busy).push(order);
        // its journaled stamp is no take of this book's: no bar is kept from it, as before
        self.ids.push((key, request.order_client_id, None, i64::MIN));
        if request.time_in_force == TimeInForce::PostOnly && request.release.is_some() {
            self.post_only_at_release.edit(&mut self.busy).push(key);
        }
        if matches!(request.time_in_force, TimeInForce::Gtd | TimeInForce::Day) {
            // a day order's day is the one it was placed on, not the first bar after the boot; an unstamped request's,
            // its registration's. An operator's order journaled before the core stamped it is one: the node's wire
            // order carries no stamp, so its one door wrote `0`
            // (`crates/vike-tradehub/src/server/control/lowering.rs`). Its deadline is the one it was born with.
            self.keep_deadline(key, request, rec.created_ms);
        }
        true
    }
}
