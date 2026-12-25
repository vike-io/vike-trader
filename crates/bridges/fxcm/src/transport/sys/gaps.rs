//! Why this session cannot do something: the answer a shim built before an export earns, naming the file and the remedy.

use super::{FxcmError, FxcmSession};
use crate::refusals::RefusalFxcmOrder;

impl FxcmSession {
    /// The refusal a shim built before ABI 2 earns for an entry point it lacks. Names the file, the
    /// version it reports and the remedy: this is what an operator reads in an `OrderRejected`.
    pub(super) fn shim_predates(&self, symbol: &str, what: &str) -> FxcmError {
        FxcmError::Native {
            code: -101,
            message: format!(
                "the shim this process opened — {} — reports ABI version {} and exports no \
                 `{symbol}`, so it cannot {what}. Reinstall the shim built from this release with \
                 `just fxcm-package <root> <shim>`; `docs/ops/fxcm-forexconnect.md` is the \
                 operator page. Market orders and unpriced limits are unaffected",
                crate::transport::loader::describe_shim_path(&self.shim.path),
                self.shim.abi_version,
            ),
        }
    }

    /// **Why this session cannot close a trade by its id**, or `None` when it can: the shim exports no `forex_connect_open_trades`
    /// or no `forex_connect_close_trade` (installed before they existed). Names the file and the remedy, and says what the missing
    /// close costs: on a hedging account an opposite market order OPENS a second trade, so the bridge refuses a
    /// reduce-only market order instead of sending it.
    pub(crate) fn close_gap(&self) -> Option<RefusalFxcmOrder> {
        let missing: Vec<&str> = [
            ("forex_connect_open_trades", self.shim.forex_connect_open_trades.is_none()),
            ("forex_connect_close_trade", self.shim.forex_connect_close_trade.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, absent)| absent.then_some(name))
        .collect();
        (!missing.is_empty()).then(|| RefusalFxcmOrder::CloseGap {
            shim: crate::transport::loader::describe_shim_path(&self.shim.path),
            missing: missing.join("`, `"),
        })
    }

    /// **Why this session cannot close a trade by its id never worse than a price**, or `None` when it can: the shim exports
    /// no `forex_connect_open_trades` or no `forex_connect_close_trade_limit` (installed before they existed). Names the file and
    /// the remedy, and why the order is refused: the market already reaches its limit, so the trade's own take-profit would
    /// sit on the wrong side of it.
    pub(crate) fn close_limit_gap(&self) -> Option<RefusalFxcmOrder> {
        let missing: Vec<&str> = [
            ("forex_connect_open_trades", self.shim.forex_connect_open_trades.is_none()),
            (
                "forex_connect_close_trade_limit",
                self.shim.forex_connect_close_trade_limit.is_none(),
            ),
        ]
        .into_iter()
        .filter_map(|(name, absent)| absent.then_some(name))
        .collect();
        (!missing.is_empty()).then(|| RefusalFxcmOrder::CloseLimitGap {
            shim: crate::transport::loader::describe_shim_path(&self.shim.path),
            missing: missing.join("`, `"),
        })
    }

    /// **Why this session cannot place a trade-bound stop or take-profit**, or `None` when it can: the shim exports no
    /// `forex_connect_open_trades` (the trades the exit binds to), no `forex_connect_open_exits` (the exits already on them) or no
    /// `forex_connect_place_exit` (installed before they existed). Names the file and the remedy, and says what the missing export
    /// costs: the only order this shim could send instead is an ENTRY order, which OPENS a trade when it is hit.
    pub(crate) fn exit_gap(&self) -> Option<RefusalFxcmOrder> {
        let missing: Vec<&str> = [
            ("forex_connect_open_trades", self.shim.forex_connect_open_trades.is_none()),
            ("forex_connect_open_exits", self.shim.forex_connect_open_exits.is_none()),
            ("forex_connect_place_exit", self.shim.forex_connect_place_exit.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, absent)| absent.then_some(name))
        .collect();
        (!missing.is_empty()).then(|| RefusalFxcmOrder::ExitGap {
            shim: crate::transport::loader::describe_shim_path(&self.shim.path),
            missing: missing.join("`, `"),
        })
    }

    /// **Why this session cannot make an instrument tradable itself**, or `None` when it can: the shim exports no
    /// `forex_connect_set_subscription` (installed before it existed), or the session is not on the `Demo` connection
    /// ([`crate::instrument::subscription::subscribe_gap`]). Asked ONCE per session by the exec thread, which then neither asks
    /// the shim nor logs the same sentence at every order.
    pub(crate) fn cannot_subscribe(&self) -> Option<String> {
        let without_export = self
            .shim
            .forex_connect_set_subscription
            .is_none()
            .then(|| crate::transport::loader::describe_shim_path(&self.shim.path));
        crate::instrument::subscription::subscribe_gap(&self.connection, without_export.as_deref())
    }
}
