//! The payload names its account: `OrderRequest::account`, and the routing that reads it.

use super::*;

#[path = "account_field/payload_account.rs"]
#[cfg(test)]
mod payload_account;

#[path = "account_field/not_running_account.rs"]
#[cfg(test)]
mod not_running_account;

#[path = "account_field/bracket_account.rs"]
#[cfg(test)]
mod bracket_account;

#[path = "account_field/stop_leg_rejected.rs"]
#[cfg(test)]
mod stop_leg_rejected;

/// [`open_order`] naming an ACCOUNT of its venue.
pub(crate) fn open_order_for(venue: &str, account: AccountLabel) -> vike_model::OrderRequest {
    vike_model::OrderRequest { account: Some(account), ..open_order(venue) }
}

/// A bracket on [`CANON`]/[`SYMBOL`] naming `account` (`None` = it names nothing).
fn bracket_for(account: Option<AccountLabel>) -> vike_model::OrderBracket {
    vike_model::OrderBracket {
        venue: CANON,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 90.0,
        take_profit: 110.0,
        account,
        order_client_id: None,
    }
}
