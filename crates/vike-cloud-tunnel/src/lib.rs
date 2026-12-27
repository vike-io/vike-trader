//! **`vike-cloud-tunnel`, the PC's half of the research cloud's door** (the cloud plan's row 11.3; the door is
//! `vike-accesshub`, decision 0320).
//!
//! `vike-trader connect https://…` starts it beside itself, the way it starts ssh for a server of one's own, and the
//! programs of the PC (vike-trader, the desktop, a local vike-mcp) then dial their hubs as they always do: on this
//! computer's hub ports, where this program listens.
//!
//! - [`tunnel`]: each connection to a hub port is carried over a WebSocket to the door's `/v1/tunnel/<hub>`, bytes
//!   both ways ([`pump`]). The hub handshake inside is the dialling program's own, signed by this PC's device key;
//!   this program never holds that key, so only the signature crosses the network.
//! - [`register`]: this PC's device key registered through the browser (RFC 8628's device flow): the key's public
//!   half and `vike-trader`'s proof of holding it go to the door, the person confirms the code on the site's page, and
//!   the door records the key for that person.
//! - [`pump`]: the one byte pump between a WebSocket and a socket, which the door's end of a tunnel runs too.
//!
//! The wire both ends speak (the door's address, the paths, the JSON) is `vike_hub_protocol::device`'s.

pub mod pump;
pub mod register;
pub mod tunnel;
