//! `OrderEmulationArm`'s methods: the lane it evaluates on, its build from an order or a record, its level and its fire.

use super::*;
use vike_model::{order_fill_price, trailing_activation_reached};

impl OrderEmulationArm {
    /// Does this arm evaluate on `lane`? The one place the request-source → lane law lives.
    pub(super) fn evaluates_on(&self, lane: OrderEmulationPriceLane) -> bool {
        match self.trigger_by {
            None | Some(TriggerBy::Last) => lane == OrderEmulationPriceLane::Last,
            Some(TriggerBy::Mark) => lane == OrderEmulationPriceLane::Mark,
            Some(TriggerBy::Index) => false,
        }
    }

    /// `order` as an arm on `trigger_by`'s lane, or `None` when its terms make none this book can hold
    /// (a field its kind's law reads is missing, or a kind the book does not arm).
    pub fn of(order: OrderResting, trigger_by: Option<TriggerBy>) -> Option<Self> {
        let armed = Self { order, trigger_by };
        armed.is_holdable().then_some(armed)
    }

    /// The arm a journaled [`vike_journal::OrderEmulationRecord`] (an arm's resolved terms, or a `Snapshot`
    /// entry's) describes, or `None` when its terms make none this book can hold: its
    /// [`vike_model::ConditionalKindTerms`] when it carries them, else today's legacy read (a trailing
    /// stop from `trail` and `extreme`, else a stop from `price`), byte for byte.
    pub fn from_record(r: &vike_journal::OrderEmulationRecord) -> Option<Self> {
        let order = match (&r.kind_terms, r.trail, r.extreme, r.price) {
            (Some(terms), ..) => terms.working_order(r.side, r.qty)?,
            (None, Some(trail), Some(extreme), _) => {
                let mut o = OrderResting::new(OrderKind::Trailing, r.side, r.qty);
                o.trail = Some(trail);
                o.extreme = Some(extreme);
                o
            }
            (None, _, _, Some(px)) => {
                let mut o = OrderResting::new(OrderKind::Stop, r.side, r.qty);
                o.price = Some(px);
                o
            }
            (None, ..) => return None,
        };
        Self::of(order, r.trigger_by)
    }

    /// The intent that arms this arm's order (an operator's core-held arm, a re-arm): the legacy
    /// `price`/`trail` for a plain stop or a trailing stop with no activation, else its
    /// [`vike_model::ConditionalKindTerms`] with those two `None`, the intent twin of
    /// `vike_journal::OrderEmulationRecord::of_arm` (never a legacy field beside the terms).
    pub fn intent(
        &self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
    ) -> vike_model::ConditionalIntent {
        let o = &self.order;
        let kind_terms = vike_model::ConditionalKindTerms::of(o);
        let legacy = kind_terms.is_none();
        vike_model::ConditionalIntent {
            venue,
            symbol,
            side: o.side,
            qty: o.size,
            price: o.price.filter(|_| legacy),
            trail: o.trail.filter(|_| legacy),
            trigger_by: self.trigger_by,
            kind_terms: kind_terms.map(Box::new),
            // the caller names the account of an order that names one (`arm_core_held_stop`)
            account: None,
        }
    }

    /// This arm armed again for `qty` (a core-held arm whose close failed): the same terms, except that a
    /// trailing arm that had REACHED its activation (it has an extreme) trails again from the mark at once,
    /// and one that had not keeps its activation level and waits for it, never trailing early.
    pub fn rearmed(&self, qty: f64) -> Self {
        let mut again = self.clone();
        again.order.size = qty;
        if again.order.extreme.is_some() {
            again.order.extreme = None;
            again.order.activation = None;
        }
        again
    }

    /// The level this arm fires at now: its trigger, a trailing arm's stop (its extreme less the trail
    /// for a sell, plus it for a buy; a trailing take-profit's mirrors it), or the activation level a
    /// trailing arm still waits for. A percent trail is its distance at the extreme it reads.
    pub fn trigger_level(&self) -> f64 {
        let o = &self.order;
        match o.extreme {
            Some(x) if trails(o) => {
                let d = o.trail_distance(x);
                // a sell stop sits below its extreme, a sell trailing take-profit above its low
                if (o.side < 0) == (o.kind != OrderKind::TrailingTakeProfit) {
                    x - d
                } else {
                    x + d
                }
            }
            None if trails(o) => o.activation.unwrap_or(0.0),
            _ => o.price.unwrap_or(0.0),
        }
    }

    /// Whether the oracle can judge this order without a field it `expect`s: one of the six kinds,
    /// with its trigger (and a stop-limit's limit), or a trail (a price or a percent) with an extreme or
    /// an activation to seed one (and a trailing-limit's offset). The book never holds anything else,
    /// so the fold never panics.
    // rustc 1.101 stopped inlining it into `ConditionalArms::add`: +1.05/bar on F0's `arms` row
    #[inline]
    pub(crate) fn is_holdable(&self) -> bool {
        let o = &self.order;
        let trails = trails(o) && (o.extreme.is_some() || o.activation.is_some());
        match o.kind {
            OrderKind::Stop | OrderKind::TakeProfit => o.price.is_some(),
            OrderKind::StopLimit => o.price.is_some() && o.limit.is_some(),
            OrderKind::Trailing | OrderKind::TrailingTakeProfit => trails,
            OrderKind::TrailingLimit => trails && o.limit_offset.is_some(),
            _ => false,
        }
    }

    /// Whether `bar` fires this arm: the fire, with the arm's terms as it rested, pushed onto `fired`
    /// (built at the push, not returned and moved there), or `None` (a trailing extreme ratcheted, or an
    /// activation reached, in place) with `fired` untouched.
    #[inline]
    pub(super) fn fire(
        &mut self,
        arm: OrderIdKey,
        bar: &Bar,
        fired: &mut Vec<OrderEmulationFire>,
    ) -> Option<()> {
        let (trigger_px, limit, armed) = match self.order.kind {
            // The oracle fires these where they rest and changes nothing it fires, so the arm is copied
            // only at a fire: today's stop and trailing stop, and a market-if-touched take-profit.
            OrderKind::Stop => (order_fill_price(&mut self.order, bar)?, None, self.clone()),
            OrderKind::Trailing | OrderKind::TrailingLimit if self.order.activation.is_some() => {
                self.walk(bar)?
            }
            OrderKind::Trailing if self.order.extreme.is_some() => {
                (order_fill_price(&mut self.order, bar)?, None, self.clone())
            }
            OrderKind::TakeProfit if self.order.limit.is_none() => {
                (order_fill_price(&mut self.order, bar)?, None, self.clone())
            }
            _ if self.order.extreme.is_none() && trails(&self.order) => {
                self.activate(bar);
                return None;
            }
            // A stop-limit, a limit-if-touched take-profit, a trailing-limit and a trailing take-profit (its
            // offset sets a limit at the fire): the oracle turns a fired one into its `Limit` in place when
            // the bar does not reach the limit, so a copy keeps the terms. (A stop-limit's adjustment, like a
            // stop's above, changes it in place only on an event that does not fire it.)
            _ => {
                let rested = self.clone();
                match order_fill_price(&mut self.order, bar) {
                    Some(px) => (px, self.order.limit, rested),
                    None if self.order.kind == OrderKind::Limit => {
                        (bar.close, self.order.price, rested)
                    }
                    None => return None,
                }
            }
        };
        fired.push(OrderEmulationFire {
            arm,
            side: armed.order.side,
            qty: armed.order.size,
            trigger_price: trigger_px,
            limit,
            armed,
        });
        Some(())
    }

    /// A trailing stop or trailing-limit with an activation level, judged on every bar it lives by the
    /// simulator's and the paper book's ONE walk along the bar's path
    /// ([`vike_fills::fill_model::trailing_path_fill`]), so the bar that activates it fires it when the
    /// path then falls through (a sell's) stop. The fire's arm is the arm as it rested with the extreme the
    /// walk reached, so a held-back or re-armed one trails from there; a trailing-limit the bar fired but
    /// did not fill rests as its `Limit` (the walk's) and fires that limit at the close.
    #[cold]
    #[inline(never)]
    fn walk(&mut self, bar: &Bar) -> Option<(f64, Option<f64>, Self)> {
        let mut rested = self.clone();
        let px = vike_fills::fill_model::trailing_path_fill(&mut self.order, bar);
        rested.order.extreme = self.order.extreme;
        match px {
            Some(px) => Some((px, self.order.limit, rested)),
            None if self.order.kind == OrderKind::Limit => {
                Some((bar.close, self.order.price, rested))
            }
            None => None,
        }
    }

    /// A trailing take-profit waiting for its activation level (none is armed with one:
    /// `vike_model::order_terms_refusal` refuses it, so this is the no-panic floor of a smuggled one): seed the
    /// extreme with `bar`'s best price (a sell's high, a buy's low) when that reaches the level by the
    /// backtest's one activation law ([`trailing_activation_reached`]).
    #[cold]
    fn activate(&mut self, bar: &Bar) {
        let o = &mut self.order;
        let Some(level) = o.activation else { return };
        let best = if o.side < 0 { bar.high } else { bar.low };
        if trailing_activation_reached(o.side, best, level) {
            o.extreme = Some(best);
        }
    }
}
