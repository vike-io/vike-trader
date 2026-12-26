//! **The answer SHAPE for [`Request::GatewayStatus`](crate::proto::Request::GatewayStatus)**: what the
//! datahub says about the gatewayhub, the one way a remote client can ask with the tradehub down
//! (`docs/decisions/0252-the-cli-and-the-mcp-server-are-two-doors-over-one-client-and-every-hub-has-its-own-client.md`'s
//! verdict 6: the CLI and MCP link no gatewayhub client and see it through the hubs).
//!
//! A down gatewayhub is an ANSWER here, never an error and never an empty report:
//! [`GatewayStatusReply::reached`] is false and [`GatewayStatusReply::error`] holds the words
//! `vike_gatewayhub_client::client::gateway_text` spells, the one spelling an operator greps for.
//!
//! **No copy of the gatewayhub's types.** Its word about itself is the one status block every daemon answers
//! ([`GatewayStatusReply::status`], `vike_hub_protocol::status::DaemonStatus`, relayed as it came), and every other
//! field is a name list or a row type below both clients (`vike_catalog::held_list::HeldListRefusal`). The server's
//! relay (`crates/vike-datahub/src/server/gateway_status.rs`'s `relayed`) destructures the gatewayhub's
//! `GatewayStatusReport` whole, so a new field there does not compile until somebody decides whether it crosses. Its
//! budget rows do not: they are SHADOW counters of order commands only (`crates/vike-gatewayhub/src/budget/mode.rs`'s
//! `MODE`), and beside a daemon's health they would read as headroom.
//!
//! ⚠ **Not every role may read this answer**: its venue lists and kept-list refusals say which venues the box serves
//! and holds keys for. The block is the part every role may read, on each hub's own `Status` verb.

use serde::{Deserialize, Serialize};
use vike_hub_protocol::status::DaemonStatus;

/// What the datahub could say about the gatewayhub just now: at most a second or two old.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayStatusReply {
    /// The gatewayhub completed the datahub's handshake.
    pub reached: bool,
    /// Why there is no [`status`](Self::status), as a complete `gatewayhub <addr>: ...` sentence. `None` exactly when
    /// there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The gatewayhub's own status block, as it answered its `Status` verb. `None` with `reached` true is a daemon that
    /// took the handshake and gave none: a stalled one, or one older than the verb. A client from before this field
    /// reads the reply as that too (it looked for `report`, which no current datahub writes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<DaemonStatus>,
    /// The market-data venues it serves, in advertisement order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub market_data_venues: Vec<String>,
    /// The credentialed-data venues it serves, in advertisement order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credentialed_data_venues: Vec<String>,
    /// Every venue whose last kept-list read the daemon made was refused (oanda's start or refresh read, ig's list
    /// walk), in words and with when, read from the daemon's memory and asking no venue. `vike-trader trade health` shows
    /// each as a `lists` row. Empty from an older daemon or datahub.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub list_refusals: Vec<vike_catalog::held_list::HeldListRefusal>,
}

/// **The answer to [`Request::CredentialsChanged`](crate::proto::Request::CredentialsChanged)**: what the running
/// gatewayhub did when the datahub told it an account's credentials changed (decision 0287). The same rule as
/// [`GatewayStatusReply`]: a gatewayhub that is down (or too old to be told) is an ANSWER, `reached` false with the
/// words in `error`, never a protocol error, because the operator's write has already landed and only its live
/// effect is in question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialsChangedReply {
    /// The gatewayhub took the datahub's handshake (`false`: none is running, or it cannot be dialled).
    pub reached: bool,
    /// The route keys (`binance#ALT`) of the sessions it reconnected; empty when it runs none of the account (its
    /// next start reads the store anyway) or was not reached.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reconnected: Vec<String>,
    /// Why it was not told, as a complete `gatewayhub <addr>: ...` sentence (not reached, too old for the verb, or it
    /// runs no trade lane). `None` exactly when it answered the verb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
