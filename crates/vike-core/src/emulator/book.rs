//! `OrderEmulationBook`'s methods: an arm's route leaving it, an operator's id tied to an arm, and the restore.

use super::*;
use vike_model::OrderType;
use vike_venues::OrderEmulationKind;

impl OrderEmulationBook {
    /// Take arm `arm` out of [`Self::cond_engine`], handing back its route (its tie to an operator's id with it): every
    /// site an arm leaves its book calls this, so no row outlives the arm. The operator's id stays spent
    /// ([`Self::spent_order_client_ids`]).
    pub(crate) fn forget_arm(&mut self, arm: OrderIdKey) -> Option<OrderEmulationArmRoute> {
        self.cond_engine.remove(arm)
    }

    /// **A restored arm a PAPER engine's quote lane judges comes back as a tick judged it**
    /// ([`ConditionalArms::mark_restored`]; the lane is `CoreThread::fire_paper_conditionals`, which judges every arm on
    /// a stated `paper` engine, the knob off too). Its book is found here, so the restore's generic step
    /// (`CoreThread::restore_arm_routes`) reads only the tier of the engine it resolved. Cold: once per restored arm on
    /// a paper engine.
    #[cold]
    #[inline(never)]
    pub(crate) fn mark_restored_on_paper(&mut self, arm: OrderIdKey) {
        if let Some(book) = self.order_emulation_arms.values_mut().find(|b| b.contains(arm)) {
            book.mark_restored(arm);
        }
    }

    /// The live arm the operator armed under the id `named` is the key of, if one rests: a walk of the armed rows (a
    /// handful; a cold door's question, asked only while an arm rests).
    pub(crate) fn arm_named_by(&self, named: OrderIdKey) -> Option<OrderIdKey> {
        self.cond_engine.iter().find(|(_, r)| r.named == Some(named)).map(|(arm, _)| arm)
    }

    /// Tie live arm `arm` (its row in [`Self::cond_engine`]) to the operator's id `named` and spend the id (first armed
    /// at `at`). One id names ONE live arm: a second live arm under it is a defect upstream (`lower_submit` refuses the
    /// repeat, a re-arm follows a fire that forgot the first), so the first tie is kept and the defect is said (its ids
    /// rendered by `sessions`, the core's table), never a panic.
    pub(crate) fn tie(
        &mut self,
        named: OrderIdKey,
        arm: OrderIdKey,
        at: i64,
        sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    ) {
        self.spent_order_client_ids.insert_absent(named, at);
        match self.arm_named_by(named) {
            Some(held) if held != arm => {
                let (order_client_id, held, arm_id) =
                    (sessions.render(named), sessions.render(held), sessions.render(arm));
                debug_assert!(
                    false,
                    "order client id {order_client_id} names two arms: {held}, {arm_id}"
                );
                tracing::error!(
                    target: "vike_core::core",
                    order_client_id = order_client_id.as_str(),
                    held = %held,
                    arm_id = arm_id.as_str(),
                    "an operator's order client id already names a live arm: the second tie is not kept"
                );
            }
            _ => {
                if let Some(row) = self.cond_engine.get_mut(arm) {
                    row.named = Some(named);
                }
            }
        }
    }

    /// The entity a restart hands back: the trigger books as `assemble_core` rebuilt them
    /// (`restore_conditional_books`, unchanged) and the working parents a `Snapshot` carried, each law rebuilt
    /// from its saved state (`load_state`, which marks its slot restored). Cold: once per boot.
    pub(crate) fn restore(
        conditionals: ConditionalBooks,
        saved: Vec<vike_journal::JournalSnapshotOrderEmulation>,
        sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    ) -> Self {
        let mut book = Self { order_emulation_arms: conditionals, ..Self::default() };
        for s in saved {
            let route = if s.request.order_type == OrderType::Pegged {
                OrderEmulationKind::Chase
            } else {
                OrderEmulationKind::Iceberg
            };
            // A child the book knows of is awaited with no deadline; with none, the slot gives up at
            // its first hook (a no-op cancel: the book names no child) and the next one places.
            let deadline = if s.child.is_some() { i64::MAX } else { 0 };
            let mut law = OrderEmulationLaw::of(&s.request, route, deadline);
            // The journal keeps the law's state as its JSON document (`OrderEmulationLaw::saved`).
            let state = vike_model::StrategyState::from_json_value(&s.law);
            // a law that refuses its state ends the parent (`vike_execution::emulated`'s module doc)
            let state_refused = match law.hooks::<crate::runtime::LiveBroker>().load_state(&state) {
                Ok(()) => false,
                Err(refusal) => {
                    tracing::warn!(
                        target: "vike_core::core",
                        mount_id = s.mount_id.map_or("", vike_model::MountId::name),
                        order_client_id = %sessions.display(s.request.order_client_id),
                        reason = %refusal,
                        "an emulated order's law refused its saved state at the restore: it ends"
                    );
                    true
                }
            };
            let waiting = s.child.map(|c| crate::NoteCoreEmulatedWait::ChildUnconfirmed {
                child: sessions.render(c),
            });
            let waiting_says = waiting
                .as_ref()
                .map(|w| std::sync::Arc::new(vike_errors::KeptError::from(w.error_code())));
            // the live child's id, as the `Snapshot` keeps it, so its events reach the law's slot under its own id; a
            // child it names no id for (a `Snapshot` written before the key) takes a fresh id of the law's space, so
            // its first event adopts it (`OrderEmulationChildSlot::on_order_event`)
            let mut ids = vike_model::OrderStrategyIds::default();
            let child_id = s.child.map(|_| match s.child_id {
                Some(id) => {
                    ids.resume_above(id);
                    id
                }
                None => ids.mint(),
            });
            // the children the `Snapshot` keeps, keys of the table the restore read them into (the core's)
            book.restored.push(OrderEmulation {
                route_key: s.route_key,
                mount_id: s.mount_id,
                request: s.request,
                law: Some(law),
                unconfirmed: s.child.is_some(),
                child: s.child,
                child_id,
                ids,
                children: s.children,
                filled: s.filled,
                average_price: s.average_price,
                child_qty: s.child_qty,
                child_filled: s.child_filled,
                heard: Vec::new(),
                seen_ms: i64::MIN,
                waiting,
                waiting_says,
                state_refused,
            });
        }
        book
    }
}
