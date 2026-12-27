//! The in-app AI chat's model clients (Studio SP3 Part B): the provider-agnostic `LlmClient` seam and its
//! Anthropic and Cerebras clients over blocking `ureq`, on the user's own key (BYOK). Headless; the
//! StudioChatPane in `vike-studio` drives one over the `vike-mcp` tool table, the tools and instructions
//! Claude is given (`crates/vike-studio/src/panes/chat/mod.rs`'s `converse`).
//!
//! ⚠ **No prompt and no tool of its own** (the research-cloud plan's (ц), the owner's "yes" of 2026-12-09: one
//! set of AI tools). The Rhai system prompt, the `submit_strategy` and `record_learning` tools, the
//! generate-check-backtest-repair loop, its client-side deflation and the trial ledger it kept on the PC were
//! deleted on 2026-12-10: the chat runs the server's tools, and every backtest it runs is a run the backtest
//! server saves and counts.

#![warn(unreachable_pub)]

pub mod anthropic;
pub mod cerebras;
pub mod client;
pub mod provider;

pub use client::{LlmClient, LlmError, ToolCall, ToolSpec};
pub use provider::{Provider, make_client};
