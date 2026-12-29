//! The order events and the applied fills of the mounted strategies, each delivered to the mount that minted its order,
//! and the terminal-order-client-id prune. The role is three files: this page (its contract, and the types both sides
//! name), `crates/vike-core/src/runtime/hot/order_events.rs` (the backtest path: `dispatch_applied_fills` and its
//! rounds, `dispatch_order_events`, `deliver_order_event`, the slot delivery, the prune, `own_order_client_id`) and
//! `crates/vike-core/src/runtime/cold/order_events.rs` (the rare arms: a declared mount's delivery, a fill no mount
//! owns, a waiting mount's own fill, the ownership file's records, `restore_owned_order`, `tell_modify_refused`).
//!
//! **The per-mount ledger takes what the ACCOUNT folded, when the account holds a foreign-quoted symbol.**
//! `crates/vike-core/src/runtime/hot/order_events.rs`'s `dispatch_applied_fills` (its `dispatch_applied_fills_rounds`) reads `AppliedFill::fx` (the
//! effective contract value and the commission as booked in the account's currency) instead of re-reading the value:
//! the bounded drain leaves fills for the next message, so a re-read could price a fill at a rate that has since moved, and
//! the raw commission may be in the symbol's currency. Every other account has `None` there and reads the value it always
//! read, with the commission THE ACCOUNT booked (`vike_execution::Account::commission_in_quote`: the raw figure on a linear
//! contract, the coin commission at the fill price on an INVERSE one). It runs per fill after the fold, off the book-message hop.
//! ⚠ A COIN LEDGER's account books the coin (decision 0258) while its mount rows keep the dollars at the exit, so the
//! Residual row (`account_net_realized_in`, which values the account's coin at the price) carries the revaluation of the
//! coin the mounts' closes left in the wallet.

/// What a delivery's hook reads that the mount's step broker does not keep from its step: the lane computes it,
/// `CoreThread::deliver_to_slot` writes it over that broker in its slot.
pub(in crate::runtime) struct DeliveryReads {
    pub(in crate::runtime) engine: usize,
    pub(in crate::runtime) symbol: vike_marketdata::Symbol,
    /// The hook's price: `NAN` where it is valued when the hook asks ([`DeliveryQuotes`], off `mark`), else the one
    /// valued before the hook (a delivery that started the mount or told its status first,
    /// `CoreThread::mount_started_and_told`).
    pub(in crate::runtime) price: f64,
    /// The key whose account mark the hook's price is ([`delivery_price`]): an order event's own, a fill's on the
    /// venue the core keeps, `None` for a fill of a venue it keeps none of (its own price answers).
    pub(in crate::runtime) mark: Option<vike_model::InstrumentKey>,
    pub(in crate::runtime) now: i64,
    /// The dispatching symbol a declared mount's views give no row (a fill's: its scalars answer for it), `None` for
    /// an order event; the views themselves are built by `CoreThread::deliver_to_slot` for a declared mount only.
    pub(in crate::runtime) skip: Option<vike_marketdata::Symbol>,
    pub(in crate::runtime) lends: Lends,
}

/// **The price a delivery's hook reads**, off `mark`, the account mark of its key (`vike_execution::Engine::account_mark`):
/// an order event's (`fill_price` `None`) that mark, `0.0` where there is none; a fill's that mark where it is above
/// zero, else the fill's own price `fill_price` (before a first mark). One law for the two places that value it.
///
/// How often: once per delivery whose hook asks its price ([`DeliveryQuotes`]' `price_asked`, at the ask), and once per
/// delivery that starts its mount or tells its status first (`CoreThread::mount_started_and_told`); never on a bench
/// row's delivery, whose hooks ask none.
#[inline]
pub(in crate::runtime) fn delivery_price(mark: Option<f64>, fill_price: Option<f64>) -> f64 {
    let mark = mark.unwrap_or(0.0);
    match fill_price {
        Some(fill) => {
            if mark > 0.0 {
                mark
            } else {
                fill
            }
        }
        None => mark,
    }
}

/// **A delivery's quotes, its price valued when the hook asks** (the xv census' A2): the lane's own (`quotes`: an order
/// event's strategy equity and a declared mount's legs' positions and prices; a fill's declared legs, `None` for a
/// mount that declared none, whose fill wrote every other figure) and the hook's price ([`delivery_price`]): the account
/// mark of `mark` off `engine`, read by the indices the slot's broker kept (`seen`, `MountBroker::mark_seen`), and
/// `fill_price`, a fill's own. The broker's `price` field holds `NAN`, which sends `LiveBroker::price_now` here. The hook
/// borrows `engine` for its call and its verbs only buffer, so nothing moves the mark between the delivery's start and
/// the ask: the answer is the one the delivery valued before its hook (a debug build asserts it, `valued`).
pub(in crate::runtime) struct DeliveryQuotes<'a, C: vike_execution::ExecutionClient, Q> {
    pub(in crate::runtime) quotes: Option<Q>,
    pub(in crate::runtime) engine: &'a vike_execution::Engine<C>,
    pub(in crate::runtime) mark: Option<vike_model::InstrumentKey>,
    pub(in crate::runtime) seen:
        &'a std::cell::Cell<Option<vike_execution::price_board::AccountMarkSlots>>,
    pub(in crate::runtime) fill_price: Option<f64>,
    /// A debug build's hook price as the delivery valued it before its hook (`CoreThread::deliver_to_slot_as`), which
    /// every answer at the ask is asserted equal to.
    #[cfg(debug_assertions)]
    pub(in crate::runtime) valued: f64,
}

impl<C: vike_execution::ExecutionClient, Q: crate::runtime::broker::slot::StepQuotes>
    crate::runtime::broker::slot::StepQuotes for DeliveryQuotes<'_, C, Q>
{
    fn equity(&self) -> f64 {
        self.quotes.as_ref().map_or(f64::NAN, Q::equity)
    }

    fn asked_equity(&self) -> Option<f64> {
        self.quotes.as_ref()?.asked_equity()
    }

    fn position(&self, name: vike_marketdata::Symbol) -> Option<f64> {
        self.quotes.as_ref()?.position(name)
    }

    fn price(&self, name: vike_marketdata::Symbol) -> Option<f64> {
        self.quotes.as_ref()?.price(name)
    }

    fn share(&self, at: vike_model::InstrumentKey) -> Option<(f64, f64)> {
        self.quotes.as_ref()?.share(at)
    }

    fn price_asked(&self) -> f64 {
        let mark = self.mark.and_then(|key| self.engine.account_mark_kept(key, self.seen));
        let price = delivery_price(mark, self.fill_price);
        #[cfg(debug_assertions)]
        assert_eq!(
            price.to_bits(),
            self.valued.to_bits(),
            "a delivery's price valued at the ask is not the one its start valued"
        );
        price
    }
}

/// How a delivery's hook reads its symbol's position, its equity and its series: a fill's own figures, or an order
/// event's read at the ask.
pub(in crate::runtime) enum Lends {
    /// A fill: the position and its average after THIS fill, the mount's row it folded into (a strategy sees only its
    /// own share, `CoreThread::dispatch_applied_fills`), the contract value
    /// it folded with, the strategy equity after it, the mount's series' history, by its id, borrowed (`None`: a
    /// mount with no series, whose hook reads the broker's own empty one), and the fill's own price (the hook's where
    /// no mark is above zero, [`delivery_price`]).
    Fill {
        position: f64,
        average_price: f64,
        value: vike_model::ContractValue,
        equity: f64,
        series: Option<usize>,
        price: f64,
    },
    /// An order event: the position (the mount's share), the contract value and the quote rate read when the hook asks
    /// (`StepReads`, as a tick step lends them), its strategy equity valued when the hook asks (`kept`: the bar
    /// step's that placed the order while its key stands, `CoreThread::kept_step_equity`, so none is valued again),
    /// and the mount's series' history, by its id, borrowed (`None`: no series).
    AtTheAsk { series: Option<usize>, kept: Option<f64> },
}
