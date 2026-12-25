//! **One venue network's per-IP connection and subscription count** ([`DataClientBusIpBudget`]), shared by the
//! market-data engine of that network and by every socket the venue's EXEC side opens there
//! (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`).
//! Hyperliquid allows 10 WebSocket connections and 1,000 subscriptions per IP, its order side's user-data sockets
//! included, so the engine must count those before it dials one more.
//!
//! - **The engine TAKES** ([`DataClientBusIpBudget::take`]): a new connection or a new stream past the ceiling its row
//!   states is refused, and spends nothing.
//! - **The exec side COUNTS** ([`DataClientBusIpBudget::count`]): its sockets are never refused here (an order path
//!   outranks a price stream); they only shrink what the engine may take. A count moves no ownership: the exec side
//!   keeps dialling and redialling its own socket.
//! - A [`DataClientBusIpTicket`] gives its share back when it is dropped.
//!
//! The budget stores no ceiling: the taker hands in its row's (`vike_data::market_data_limits::MarketDataLimits`'s
//! `max_connections` and `max_subscriptions`). A venue with no shared budget gets one of its own per engine.

use std::sync::{Arc, Mutex};

use vike_utility::mutex::lock;

/// Connections and subscriptions: what a budget has handed out, or one ticket's share of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DataClientBusIpUse {
    pub connections: usize,
    pub subscriptions: usize,
}

impl DataClientBusIpUse {
    /// One connection.
    pub const CONNECTION: Self = Self { connections: 1, subscriptions: 0 };
}

/// One venue network's count (the module doc).
#[derive(Debug, Default)]
pub struct DataClientBusIpBudget {
    used: Mutex<DataClientBusIpUse>,
}

/// A share of a [`DataClientBusIpBudget`], given back on drop.
#[derive(Debug)]
#[must_use = "dropping the ticket gives its share back at once"]
pub struct DataClientBusIpTicket {
    budget: Arc<DataClientBusIpBudget>,
    share: DataClientBusIpUse,
}

impl DataClientBusIpBudget {
    /// What is handed out now, the exec side's counts included.
    #[must_use]
    pub fn used(&self) -> DataClientBusIpUse {
        *lock(&self.used)
    }

    /// Count `share` (an exec side's socket and its subscriptions), never refused.
    pub fn count(self: &Arc<Self>, share: DataClientBusIpUse) -> DataClientBusIpTicket {
        let mut used = lock(&self.used);
        used.connections += share.connections;
        used.subscriptions += share.subscriptions;
        DataClientBusIpTicket { budget: Arc::clone(self), share }
    }

    /// Take `share` while it keeps the count within `max_connections` and `max_subscriptions` (`None`: no ceiling).
    ///
    /// # Errors
    /// The share would pass a ceiling: what is handed out now, nothing taken.
    pub fn take(
        self: &Arc<Self>,
        share: DataClientBusIpUse,
        max_connections: Option<usize>,
        max_subscriptions: Option<usize>,
    ) -> Result<DataClientBusIpTicket, DataClientBusIpUse> {
        let mut used = lock(&self.used);
        let past = |max: Option<usize>, now: usize, more: usize| {
            more > 0 && max.is_some_and(|max| now + more > max)
        };
        if past(max_connections, used.connections, share.connections)
            || past(max_subscriptions, used.subscriptions, share.subscriptions)
        {
            return Err(*used);
        }
        used.connections += share.connections;
        used.subscriptions += share.subscriptions;
        Ok(DataClientBusIpTicket { budget: Arc::clone(self), share })
    }
}

impl DataClientBusIpTicket {
    /// Split `part` (at most this ticket's share) off into a ticket of its own: each then gives its own part back.
    pub fn split_off(&mut self, part: DataClientBusIpUse) -> DataClientBusIpTicket {
        let part = DataClientBusIpUse {
            connections: part.connections.min(self.share.connections),
            subscriptions: part.subscriptions.min(self.share.subscriptions),
        };
        self.share.connections -= part.connections;
        self.share.subscriptions -= part.subscriptions;
        DataClientBusIpTicket { budget: Arc::clone(&self.budget), share: part }
    }
}

impl Drop for DataClientBusIpTicket {
    fn drop(&mut self) {
        let mut used = lock(&self.budget.used);
        used.connections = used.connections.saturating_sub(self.share.connections);
        used.subscriptions = used.subscriptions.saturating_sub(self.share.subscriptions);
    }
}
