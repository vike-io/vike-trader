//! COLD: the `LiveBroker` view past the backtest path: a lent hook's view (`new`, for every hook `step_mount_hook_any`
//! runs), the L2 book a sandboxed mount keeps by refcount (`shared_l2_book`, `lending_l2_book`), a sandboxed mount's id
//! counter (`order_ids`, `spend_order_ids_through`), whether a hook is a warm bar's (`warming_up`) and a delivery's price
//! valued at the ask (`price_asked`). The
//! role's contract and its types: `crates/vike-core/src/runtime/broker/mod.rs`; the backtest path:
//! `crates/vike-core/src/runtime/hot/broker.rs`.

use crate::runtime::broker::Lent;
use crate::runtime::broker::slot::{StepLane, StepReads};

use super::*;

std::thread_local! {
    /// The book the core's book lane is delivering, by its `Arc`, while its hearers' `on_l2_book` run on this thread
    /// ([`LiveBroker::lending_l2_book`]). A thread-local rather than a broker field, so no step of any other lane writes
    /// or carries one more word.
    static LENT_L2_BOOK: std::cell::RefCell<Option<Arc<vike_marketdata::L2Book>>> =
        const { std::cell::RefCell::new(None) };
}

impl<'a> LiveBroker<'a> {
    /// `state` lent as it is: every read is a field of it.
    ///
    /// How often: once per hook a lent lane runs (`step_mount_hook_any`: a lifecycle, a status, a mark, a timer, a
    /// book) and per emulated law's hook; never per bar step or per fill.
    pub fn new(state: &'a mut LiveBrokerState) -> Self {
        LiveBroker { state, step: Lent::Fields }
    }

    /// **`book` by the `Arc` the core's book lane shares**, while the lane lends exactly that book
    /// ([`Self::lending_l2_book`]): a hook that keeps the book past its call (a sandboxed mount's queue, `RemoteStrategy`
    /// in vike-tradehub-core) takes a refcount instead of copying every level on the fold thread. `None` for a book the
    /// lane did not lend (a test's, one copied before the call).
    ///
    /// How often: once per L2 book a hook keeps past its call (a sandboxed mount's queue): live only.
    pub fn shared_l2_book(
        &self,
        book: &vike_marketdata::L2Book,
    ) -> Option<Arc<vike_marketdata::L2Book>> {
        LENT_L2_BOOK.with_borrow(|lent| {
            lent.as_ref().filter(|lent| std::ptr::eq(Arc::as_ptr(lent), book)).cloned()
        })
    }

    /// Run `f` with `book` lent to every [`Self::shared_l2_book`] this thread asks meanwhile: what the `Ingest::Book` arm
    /// wraps its hearers in, and a test's way to call `on_l2_book` as the lane does. A panic inside `f` leaves the lend
    /// standing until the next one replaces it (it keeps that one book alive, nothing more).
    ///
    /// How often: once per L2 book the core's book lane delivers to its hearers: live only, never a bar step.
    pub fn lending_l2_book<R>(book: &Arc<vike_marketdata::L2Book>, f: impl FnOnce() -> R) -> R {
        LENT_L2_BOOK.set(Some(Arc::clone(book)));
        let out = f();
        LENT_L2_BOOK.set(None);
        out
    }

    /// Whether this hook is a live mount's WARM bar ([`StepLane::BarWarm`], decision 0195's item 9): every order it
    /// places is refused `warming-up` before it reaches an engine (`crates/vike-core/src/runtime/cold/warm_start.rs`'s
    /// `deny_warm_orders`). What a sandboxed strategy's proxy reads to hand its child a warm bar, not a live one.
    ///
    /// How often: once per bar hook of a sandboxed mount (its proxy asks); never on a history core's path.
    #[must_use]
    pub fn warming_up(&self) -> bool {
        matches!(self.step, Lent::Step(StepReads { lane: StepLane::BarWarm(_), .. }))
    }

    /// The mount's id counter this hook was lent ([`LiveBrokerState::ids`]): what a sandboxed child's replay lines up
    /// with the ids the child minted (`OrderStrategyIds::next_is`) and reads the mount's last id from.
    ///
    /// How often: once per reply a sandboxed mount's replay lines up with its ids: live only.
    #[inline]
    pub fn order_ids(&mut self) -> &mut vike_model::OrderStrategyIds {
        &mut self.state.ids
    }

    /// **Spend the mount's ids through `id`** (decision 0313): ids its strategy heard as its own that the core never
    /// took (a reply its sandbox or its in-process view refused, answered `Rejected`), so no id the core mints for the
    /// mount on its own (a rebalance's child, a leg it denies, `CoreThread::mint_order_id`) is one of them. The drain
    /// takes the raised counter back as a mint's, from a hook that buffered nothing else too
    /// (`CoreThread::take_back_order_ids`); an `id` at or below the counter changes nothing.
    ///
    /// How often: once per sandboxed mount's reply that spent ids the core never took: live only.
    pub fn spend_order_ids_through(&mut self, id: vike_model::OrderStrategyId) {
        if self.state.ids.last() < Some(id) {
            self.state.ids.resume_above(id);
            // a quiet drain takes no counter back (`CoreThread::drain_broker`): this hook's is not quiet
            self.state.buffered = true;
        }
    }

    /// [`Self::price_now`] where the state's field is `NAN`: a delivery's price, valued off its quotes when the strategy
    /// asks ([`slot::StepQuotes::price_asked`]: an order event's lane, [`StepLane::TickAsked`] or
    /// [`StepLane::DeclaredTick`], and a fill's, `Lent::Fill`); every other lane's `NAN` is its answer.
    ///
    /// How often: once per price a delivery's hook reads (no bench row's hook reads one); and once per price read on a
    /// lane whose price is `NAN`. Cold: most deliveries read none.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn price_asked(&self) -> f64 {
        match self.step {
            Lent::Step(StepReads {
                lane: StepLane::TickAsked(q) | StepLane::DeclaredTick(q, _),
                ..
            })
            | Lent::Fill(_, _, q) => q.price_asked(),
            _ => f64::NAN,
        }
    }
}
