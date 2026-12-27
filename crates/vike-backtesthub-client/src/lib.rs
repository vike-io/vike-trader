//! vike-backtesthub-client — the LIGHT client half of the backtesthub.
//!
//! The wire [`proto`]col of the verbs that RUN something, the blocking [`BacktesthubClient`], a run's whole
//! typed answers ([`wire_studio`]) and their summaries ([`summary`]). Every hub reached from outside has
//! its own client (`docs/decisions/0252-the-cli-and-the-mcp-server-are-two-doors-over-one-client-and-every-hub-has-its-own-client.md`,
//! verdict 4); this one left `vike-datahub-client` with zero bytes changed on the wire, frozen by
//! `tests/backtest_plane_wire_pin.rs`.
//!
//! # Why it stays light
//!
//! It names `vike-hub-protocol`, `vike-model`, the result and formula floors and a run's documents (`vike-runs`) and
//! nothing else: no store, no
//! simulator, no harness, no DataFusion. The engine lives in `vike-backtest` and the daemon in
//! `vike-backtesthub`; the GUI and the CLI link this crate to ask, never to run.
//!
//! What both data-plane hubs share (the frame codec, the keyed handshake, the connection, which verb
//! belongs to which hub) is `vike-hub-protocol`'s, below both clients.

pub mod client;
// A run's data plan (`data.explain`), typed: its types, its two judgements' verdicts and its own lines (protocol 10).
pub mod data_plan;
// A summary's words form (protocol 10): what a saved run holds and an edge prints, and the two conversions.
pub mod document;
// The ONE file service of a user's home: list, read, write and delete under `users/<id>/` (the cloud plan's row 11.5).
pub mod home_files;
// A run submitted as a JOB: its id, its state (decision 0078's amendment of 2026-12-10).
pub mod job;
// A JSON `null` where a float is asked reads as NaN: a whole report's JSON body and a kept answer's text (protocol 10).
pub mod json_nan;
// What a msgpack body carries that a JSON one does not: the whole reports' text with no JSON inside JSON, the long
// lists as columns ("JSON only at the edges", 2026-11-19, `vike_hub_protocol::features::FEATURE_WIRE_MSGPACK`).
pub mod msgpack_body;
// A run's price in runs, asked before it runs (the research-cloud plan's row 4.7).
pub mod price;
pub mod proto;
// The backtesthub's refusals a client decides on, sent as the hubs' refusal frame.
pub mod refusals;
// A report of any kind, typed (protocol 10, the owner's "unified typized report"): its known parts, the tree of what
// its producer emitted, and the ONE renderer of its words.
pub mod report;
// The versioned strategy SDK's source as the server serves it to the Studio (decision 0296, verdict 3).
pub mod sdk_source;
// The ONE verdict on writing a strategy file a LIVE mount trades (the owner's ruling of 2026-12-10), and its refusals.
pub mod strategy_save;
// The research verbs' answers: what a study run on the server reports and the listings the Studio's
// Research pane reads, since studies run only on the server (the owner's ruling of 2026-11-19).
pub mod study;
pub mod summary;
// The negotiation suites' one fake peer, compiled once here instead of once per binary. Behind
// `test-support`, which only dev edges turn on.
#[cfg(feature = "test-support")]
pub mod test_support;
// `TradingRecord` <-> `wire_studio::TradingRecordWire`, both halves beside the DTO (it was
// `vike_backtest::wire_record` until 2026-11-10; the module doc says why it moved).
pub mod wire_record;
pub mod wire_studio;

pub use client::BacktesthubClient;
