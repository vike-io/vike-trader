//! [`RebalanceLaw`]'s steps (the module doc's "The machine"): accept, the drive at each engine's boundary, the
//! interruption, the restart, and the engine naming each child it placed ([`RebalanceLaw::placed`]). Each step
//! returns the acts its engine carries out, in order. Every order is named by its id; no text is compared.

use vike_marketdata::Symbol;
use vike_model::events::CancelCause;
use vike_model::{OrderStrategyId, RebalanceRequest, RefusalOrderDenial};

use super::{
    DEAD_ZONE_UNITS, DEFAULT_CASH_BUFFER, RebalanceAct, RebalanceBook, RebalanceBroken,
    RebalanceChild, RebalanceEnd, RebalanceEnded, RebalanceLaw, RebalanceLegDenied, RebalancePhase,
    RebalancePlan, RebalanceSeam, child_label, fit, plan, rebalance_name,
};

impl RebalanceLaw {
    /// Accept `request` on `seam`: refused whole (nothing sent) when [`plan`] refuses it on the book now, else wave
    /// 0 cancels the mount's working opening orders on its legs, and the plan waits for each of them, and for
    /// `waits` (a replaced rebalance's children, which its [`Self::end_by`] cancelled), to end. With nothing to
    /// wait for it plans at once, on this same book.
    pub fn accept(
        request: RebalanceRequest,
        seam: &impl RebalanceSeam,
        waits: Vec<OrderStrategyId>,
    ) -> Result<(Self, Vec<RebalanceAct>), RebalanceBroken> {
        let book = book_of(seam, &request)?;
        let planned = plan(&book)?;
        let mut waits = waits;
        waits.retain(|&order| seam.works(order));
        let mut law = RebalanceLaw {
            request,
            phase: RebalancePhase::Clearing,
            waiting: waits,
            children: Vec::new(),
            wanted: Vec::new(),
            at_plan: Vec::new(),
            at_release: Vec::new(),
            notes: Vec::new(),
            restarted: false,
        };
        let mut acts = Vec::new();
        for leg in &law.request.legs {
            for order in seam.working_on(leg.leg, false) {
                if !law.waiting.contains(&order) {
                    acts.push(RebalanceAct::Cancel(order));
                    law.waiting.push(order);
                }
            }
        }
        if law.waiting.is_empty() {
            law.planned(&book, planned, seam, &mut acts);
        }
        Ok((law, acts))
    }

    /// One drive at the engine's boundary: the next step once the wave it waits on has ended, nothing while it
    /// works. Nothing allocated while nothing moves.
    pub fn drive(&mut self, seam: &impl RebalanceSeam) -> Vec<RebalanceAct> {
        let mut acts = Vec::new();
        match self.phase {
            RebalancePhase::Clearing => {
                if self.waiting.iter().any(|&order| seam.works(order)) {
                    return acts;
                }
                match book_of(seam, &self.request).and_then(|b| plan(&b).map(|p| (b, p))) {
                    Ok((book, planned)) => self.planned(&book, planned, seam, &mut acts),
                    Err(broken) => acts.push(self.ended_in(format!("not planned: {broken}"))),
                }
            }
            RebalancePhase::Reducing => {
                if self.works_any(seam, true) {
                    return acts;
                }
                if self.restarted {
                    acts.push(self.ended_in("restart: increases not sent".to_string()));
                } else {
                    match book_of(seam, &self.request) {
                        Ok(book) => self.release(&book, seam, &mut acts),
                        Err(broken) => acts.push(self.ended_in(format!("not released: {broken}"))),
                    }
                }
            }
            RebalancePhase::Increasing => {
                if !self.works_any(seam, false) {
                    acts.push(self.end(seam));
                }
            }
        }
        acts
    }

    /// End it now, as its USER asked (a cancel it did not send, a flatten, an unmount, a new rebalance): every child
    /// still working is cancelled, nothing more is sent, and it ends `Canceled` with `CancelCause::User`, the whole
    /// story (its notes so far are dropped). The cancelled ids are what a replacing rebalance waits for.
    pub fn end_by(&mut self, seam: &impl RebalanceSeam) -> Vec<RebalanceAct> {
        let mut acts: Vec<RebalanceAct> = self
            .children
            .iter()
            .filter_map(|c| c.id)
            .filter(|&order| seam.works(order))
            .map(RebalanceAct::Cancel)
            .collect();
        self.notes.clear();
        acts.push(RebalanceAct::End(RebalanceEnd::Canceled {
            cause: CancelCause::User,
            error: None,
        }));
        acts
    }

    /// The law as a restart restores it (ruling 2): before the plan it ends at once, nothing sent; between the
    /// waves it waits for its reductions and then ends with no increase sent; while the increases work it ends as
    /// usual once they end.
    pub fn restored(&mut self) -> Vec<RebalanceAct> {
        match self.phase {
            RebalancePhase::Clearing => {
                vec![self.ended_in("restart before planning: nothing was sent".to_string())]
            }
            RebalancePhase::Reducing => {
                self.restarted = true;
                Vec::new()
            }
            RebalancePhase::Increasing => Vec::new(),
        }
    }

    /// The law as the JSON document a live core keeps and journals (`serde_json::to_value`), or `Null` when it does
    /// not encode: a `Null` state reads as no law, so its rebalance ends in words with nothing sent. The ONE serde
    /// copy of the law's save (vike-core's steps and its boot tail, the journal codec's law rows); non-generic and
    /// out of line so the serde compiles here, not inside the core's generic fold (the S4 lesson, PR #4774).
    #[cold]
    #[inline(never)]
    #[must_use]
    pub fn to_document(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// The law a saved document reads as (`serde_json::from_value`), or `None` when it does not read (a `Null`, a
    /// state saved before the ids): [`Self::to_document`]'s other half, the ONE serde copy of the law's restore.
    #[cold]
    #[inline(never)]
    #[must_use]
    pub fn from_document(doc: &serde_json::Value) -> Option<RebalanceLaw> {
        serde_json::from_value::<RebalanceLaw>(doc.clone()).ok()
    }

    /// **The engine names a child it placed**: `id` is what its `OrderBroker::place` returned for the oldest
    /// [`RebalanceAct::Place`] it has not named yet. Called once per `Place`, right after carrying it, in the order
    /// the acts came, before the law's next step; a restoring engine may call it again with every child id its
    /// journal holds, in the order they were placed: an id the law already holds is nothing, as is one with no
    /// unnamed child left.
    pub fn placed(&mut self, id: OrderStrategyId) {
        if self.names_child(id) {
            return;
        }
        if let Some(child) = self.children.iter_mut().find(|c| c.id.is_none()) {
            child.id = Some(id);
        }
    }

    /// Whether `order` is one of its children: what a cancel of it, by anyone but the law, interrupts, and what a
    /// modify of it is refused for.
    pub fn names_child(&self, order: OrderStrategyId) -> bool {
        self.children.iter().any(|c| c.id == Some(order))
    }

    /// Wave 1 sent on `book`: the plan's held legs denied, its reductions placed; with none, the fit at once.
    fn planned(
        &mut self,
        book: &RebalanceBook,
        planned: RebalancePlan,
        seam: &impl RebalanceSeam,
        acts: &mut Vec<RebalanceAct>,
    ) {
        self.at_plan = positions(book);
        let name = rebalance_name(&self.request);
        for held in planned.held {
            let label = child_label(held.leg, &self.request.label);
            self.notes.push(format!("{}: held at the plan ({})", held.leg, held.denial));
            let refusal = leg_refusal(held.denial, &name, held.leg);
            acts.push(RebalanceAct::Deny { leg: held.leg, label, denial: held.denial, refusal });
        }
        self.wanted = planned.increases;
        self.phase = RebalancePhase::Reducing;
        for order in planned.reductions {
            self.send(order.leg, order.side, order.quantity, true, acts);
        }
        if self.children.is_empty() {
            self.release(book, seam, acts);
        }
    }

    /// Wave 2 on `book` (every reduction ended): a flip whose close did not reach zero sends no open, a leg left
    /// flat sheds its reduce-only exits, then the fit, its denials and its orders. With nothing sent it ends.
    fn release(
        &mut self,
        book: &RebalanceBook,
        seam: &impl RebalanceSeam,
        acts: &mut Vec<RebalanceAct>,
    ) {
        let at = positions(book);
        let position = |leg: Symbol| position_in(&at, leg);
        let reduced: Vec<Symbol> =
            self.children.iter().filter(|c| c.reduce_only).map(|c| c.leg).collect();
        let mut wanted = std::mem::take(&mut self.wanted);
        let notes = &mut self.notes;
        wanted.retain(|order| {
            let flat = position(order.leg).abs() <= DEAD_ZONE_UNITS;
            let flip = reduced.contains(&order.leg);
            if flip && !flat {
                notes.push(format!(
                    "{}: its close ended at {}, not flat: the open was not sent",
                    order.leg,
                    position(order.leg)
                ));
            }
            flat || !flip
        });
        for leg in &reduced {
            if position(*leg).abs() <= DEAD_ZONE_UNITS {
                for order in seam.working_on(*leg, true) {
                    if !self.names_child(order) {
                        acts.push(RebalanceAct::Cancel(order));
                    }
                }
            }
        }
        self.at_release = at;
        self.phase = RebalancePhase::Increasing;
        let before = self.children.len();
        match fit(book, &wanted) {
            Ok(fitted) => {
                if fitted.scale < 1.0 {
                    let by = fitted.binding.map_or("a budget".to_string(), |d| d.to_string());
                    self.notes.push(format!("every increase cut to s = {} by {by}", fitted.scale));
                }
                let name = rebalance_name(&self.request);
                for denied in fitted.denied {
                    self.notes.push(format!("{}: not sent ({})", denied.leg, denied.denial));
                    acts.push(RebalanceAct::Deny {
                        leg: denied.leg,
                        label: child_label(denied.leg, &self.request.label),
                        denial: denied.denial,
                        refusal: leg_refusal(denied.denial, &name, denied.leg),
                    });
                }
                for order in fitted.orders {
                    self.send(order.leg, order.side, order.quantity, false, acts);
                }
            }
            Err(broken) => self.notes.push(format!("no increase sent: {broken}")),
        }
        self.wanted = wanted;
        if self.children.len() == before {
            acts.push(self.end(seam));
        }
    }

    /// Send one child and remember it; its id comes back through [`Self::placed`].
    fn send(
        &mut self,
        leg: Symbol,
        side: i32,
        qty: f64,
        reduce_only: bool,
        acts: &mut Vec<RebalanceAct>,
    ) {
        let label = child_label(leg, &self.request.label);
        let child = RebalanceChild { leg, label, side, qty, reduce_only, id: None };
        self.children.push(child.clone());
        acts.push(RebalanceAct::Place(child));
    }

    /// Whether a child of the wave named (`reduce_only`: wave 1) still works; one the engine never named counts as
    /// ended (the module doc).
    fn works_any(&self, seam: &impl RebalanceSeam, reduce_only: bool) -> bool {
        self.children
            .iter()
            .any(|c| c.reduce_only == reduce_only && c.id.is_some_and(|order| seam.works(order)))
    }

    /// The end once every child ended: each child's fill judged by its leg's positions, `Filled` when nothing fell
    /// short.
    fn end(&mut self, seam: &impl RebalanceSeam) -> RebalanceAct {
        let now = book_of(seam, &self.request).map(|b| positions(&b)).unwrap_or_default();
        for child in &self.children {
            let (from, to) = if child.reduce_only {
                (&self.at_plan, &self.at_release)
            } else {
                (&self.at_release, &now)
            };
            if to.is_empty() {
                continue;
            }
            let done = (position_in(to, child.leg) - position_in(from, child.leg)).abs();
            if done < child.qty - DEAD_ZONE_UNITS.max(child.qty * 1e-9) {
                self.notes.push(format!("{}: {done} of {}", child.leg, child.qty));
            }
        }
        if self.notes.is_empty() {
            RebalanceAct::End(RebalanceEnd::Filled)
        } else {
            let notes = std::mem::take(&mut self.notes).join("; ");
            let name = rebalance_name(&self.request);
            RebalanceAct::End(RebalanceEnd::by_node(&RebalanceEnded::Short { name, notes }))
        }
    }

    /// The node's end for `why` (its words), the notes so far after them.
    fn ended_in(&mut self, mut why: String) -> RebalanceAct {
        if !self.notes.is_empty() {
            why.push_str("; ");
            why.push_str(&std::mem::take(&mut self.notes).join("; "));
        }
        let name = rebalance_name(&self.request);
        RebalanceAct::End(RebalanceEnd::by_node(&RebalanceEnded::Stopped { name, why }))
    }
}

/// The seam's book of `request`, with the buffer and the minimum the request states (the default buffer unless it
/// states one).
fn book_of(
    seam: &impl RebalanceSeam,
    request: &RebalanceRequest,
) -> Result<RebalanceBook, RebalanceBroken> {
    let mut book = seam.book(request)?;
    book.buffer = request.options.buffer.unwrap_or(DEFAULT_CASH_BUFFER);
    book.min_order = request.options.min_order;
    Ok(book)
}

/// Each leg's position on `book`.
fn positions(book: &RebalanceBook) -> Vec<(Symbol, f64)> {
    book.legs.iter().map(|leg| (leg.leg, leg.position)).collect()
}

/// `leg`'s position in `at` (`0` for a leg it does not hold).
fn position_in(at: &[(Symbol, f64)], leg: Symbol) -> f64 {
    at.iter().find(|(l, _)| *l == leg).map_or(0.0, |(_, p)| *p)
}

/// The refusal a leg that sends nothing is denied by: the gate's lane first, as every gate refusal's words are.
fn leg_refusal(denial: RefusalOrderDenial, name: &str, leg: Symbol) -> RebalanceLegDenied {
    RebalanceLegDenied::SendsNothing { denial, name: name.to_string(), leg }
}

#[path = "law_tests.rs"]
#[cfg(test)]
mod law_tests;
