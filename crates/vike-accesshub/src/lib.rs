//! **The door, `vike-backend accesshub`** (row 10.1 of the research-cloud plan; decision 0320): MCP over HTTPS for the
//! research cloud's users, and the site's pages' WebSocket to the research hubs (row 10.6), the one daemon of the box
//! a stranger reaches.
//!
//! - [`accesshub_cli`]: the program. The boot closes its fence (`vike_boot::fence`'s `Accesshub` row: its rows, its TLS
//!   files, its logs, its own port and the two research hubs', nothing else); the start checks refuse a public address
//!   without TLS, a closed fence or pass keys; no `config.accesshub_addr` row is no door.
//! - `door`: the HTTP, Streamable HTTP over sessions, its bounds and its refusals.
//! - `session`: one session, `vike_mcp::serve` on a thread of its own over a pipe, as the stdio server is served.
//! - `pass`: the pass check every `/mcp` request and every `/v1/ws` connection passes, row 10.3's `LiveJudge` behind
//!   one seam.
//! - `ws`: `/v1/ws`, the page's WebSocket to the two research hubs in their own JSON (row 10.6), judged as every hub
//!   judges a `backtester`.
//! - `device`: `/v1/device/*`, a PC's device key registered through the browser (row 11.3), recorded in the door's
//!   own file (`vike_secrets::cloud_devices`).
//! - `tunnel`: `/v1/tunnel/<hub>`, a PC's hub connection carried from `vike-cloud-tunnel` (row 11.3): the hub's own handshake,
//!   admitted by those registrations, then the real hub dialled for the registration's user.
//! - [`refusals`]: why the door does not start, and why it refused a registration step or a tunnel.
//!
//! The HTTP and TLS are `vike-transport`'s server half (decision 0299): this crate opens no socket stack of its own.

pub mod accesshub_cli;
mod device;
mod door;
mod pass;
pub mod refusals;
mod session;
mod tunnel;
mod ws;
