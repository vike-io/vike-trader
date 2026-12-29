# Vike agent skills

One directory per procedure, one `SKILL.md` each, in the [Agent Skills](https://code.claude.com/docs/en/skills)
format. Each teaches an agent something it can do with `vike-mcp` — the MCP server this
repository ships — and each carries the trigger phrases that decide when it fires.

```sh
npx skills add vike-io/vike-trader
```

| skill | tools it calls | what it is for |
| --- | --- | --- |
| [`arm-a-venue`](arm-a-venue/SKILL.md) | `node_snapshot` | What to do when a user asks an agent to arm, enable, activate, go live on, switch to demo on, connect, or "turn on" a venue (binance, bybit, okx, deribit, or any other venue) for real trading through Vike. |
| [`arm-the-dead-man-switches`](arm-the-dead-man-switches/SKILL.md) | `node_snapshot` | Configure what a running vike-tradehub does when it loses sight of a venue while orders are resting — the CONNECTION dead-man (`link_deadman_grace_ms`, on by default) and the SILENCE dead-man (`deadman_timeout_ms`, off by default), both `policy.*` settings-database rows set only with `vike-trader config set`. |
| [`connect-to-a-node`](connect-to-a-node/SKILL.md) | `list_templates`, `node_snapshot` | Get vike-mcp talking to a running vike-tradehub so node_snapshot and the order-write tools work. |
| [`get-market-data`](get-market-data/SKILL.md) | `list_series` | Get market data into the local history store so a backtest has something to run over. |
| [`manage-the-credential-store`](manage-the-credential-store/SKILL.md) | none | Inspect and write the ONE credential store Vike reads, the settings database `<project>/settings/rows/settings.db` + `<project>/settings/db/keys.db`. |
| [`read-a-backtest-report`](read-a-backtest-report/SKILL.md) | `run_backtest`, `read_trades` | Read a vike backtest report honestly — every TradingResults row (final_equity, total_return, n_trades, win_rate, sharpe, max_drawdown, profit_factor, funding_paid, per_symbol_pnl, zero_trade, strategy_failures), what the Sharpe annualization factor is for the profile's interval, the overfitting checks (n_candidates, deflated Sharpe, PBO, walk-forward consistency) to run before believing a Sharpe, and what the compact report cannot tell you (no trade list, no equity curve, no Monte Carlo). |
| [`record-and-replay-a-session`](record-and-replay-a-session/SKILL.md) | `list_series`, `run_backtest` | Record a live market feed to a tape with `vike-backend datahub --recorder-profile`, built from `vike-trader config profile create recorder` rather than a file, prove the recorder is really recording, then replay the result — a recorded market TAPE through the backtest engine via list_series + run_backtest — and say what a replay of a live session's COMMAND JOURNAL through the real core would prove. |
| [`run-a-backtest`](run-a-backtest/SKILL.md) | `list_strategies`, `list_series`, `run_backtest`, `read_trades`, `run_status`, `cancel_run` | Run a strategy over stored history on the Vike backtest daemon (series inventory from a vike-datahub) and read the report. |
| [`run-a-backtest-locally`](run-a-backtest-locally/SKILL.md) | none | Run a backtest or a parameter search on THIS machine with `vike-trader backtest run --local` — the engine runs here, with no backtest server, and reads its history from a datahub, which for files on this box is one started on them. |
| [`stop-liquidate-restart`](stop-liquidate-restart/SKILL.md) | `node_snapshot`, `set_trading_state`, `mass_cancel`, `flatten`, `close_all` | Stop trading safely on a running vike-tradehub from an agent — halt new risk (set_trading_state halted / reducing / active), cancel every resting order (mass_cancel), close positions (flatten, close_all), and restart cleanly. |
| [`sweep-and-walk-forward`](sweep-and-walk-forward/SKILL.md) | `run_sweep`, `run_walk_forward`, `run_backtest`, `read_trades`, `run_status`, `cancel_run` | Optimize a strategy's parameters honestly on the Vike backtest daemon - expand a [paramscan] grid with run_sweep, rank it (rank_by sharpe/return/max_dd/equity/multi or any metric id of the catalog) under a chosen optimizer (grid, euler, tpe, genetic), then prove the winner out of sample with run_walk_forward's anchored windows and read profitable_step_share before believing the rank. |
| [`trade-on-a-node`](trade-on-a-node/SKILL.md) | `node_snapshot`, `health_node`, `report`, `submit_order`, `submit_order_list`, `submit_combo`, `cancel_order`, `modify_order`, `flatten`, `mass_cancel`, `set_trading_state`, `close_all` | Place, change or cancel orders on a running vike-tradehub through the vike-mcp write tools (submit_order, submit_order_list, submit_combo, cancel_order, modify_order, flatten, mass_cancel, close_all, set_trading_state) using the mandatory two-call preview gate — preview first, then confirm with the preview_token — reading node_snapshot before and after, and settling an unknown outcome before any retry. |
| [`triage-a-stuck-order`](triage-a-stuck-order/SKILL.md) | `node_snapshot`, `cancel_order` | Diagnose an order on a running vike-tradehub that is neither filled nor gone — stuck, hanging, pending, un-acked, still Submitted, never accepted, not moving, missing from the venue, or an OrphanLocalOrder / MissingTerminal / UnknownOrder reconciliation alert. |
| [`write-a-rhai-strategy`](write-a-rhai-strategy/SKILL.md) | `list_templates`, `list_indicators`, `discover_params`, `validate_strategy`, `save_strategy_file`, `run_backtest` | Author a Rhai trading strategy for Vike — start from a starter template, check every indicator name against the host-bound roster, declare param() knobs, compile it (compile IS validation), read the knobs back, then backtest it. |
| [`write-a-rust-strategy`](write-a-rust-strategy/SKILL.md) | `list_strategies`, `read_strategy_file`, `build_strategy_file`, `save_strategy_file`, `run_backtest` | Author a Rust trading strategy for Vike as an order-language rule — the file header ([strategy], [params.*], [run]), the pub fn events entry, the Rule trait's on_bar, the strategy object's verbs (entry, exit, close, cancel) spelled in Rust, knobs read from Params, indicators through IndicatorLine — then build it on the server (build_strategy_file answers the compiler's diagnostics), save it and backtest it. |

## How to read a page

Each page's frontmatter carries the `description` an agent matches against (it is the whole
trigger — the format has no separate field), and a `metadata.tools` list naming the MCP tools the
procedure calls. Every tool named there is one the server really serves: the roster is held equal
to `crates/vike-mcp/src/tool_schemas.rs`'s `tools_spec` by
`crates/vike-mcp/src/tests/manifest_and_skills.rs`'s `every_skill_names_only_tools_this_server_serves`,
so a renamed tool reddens the skill that teaches it.

## These pages are generated

The tables of tool arguments, exit codes, `vike-trader` verbs and policy bounds are rendered from the
code they describe — `tools_spec`, `crates/vike-trader/src/exit.rs`'s `Exit` enum,
`crates/vike-trader/src/lib.rs`'s `COMMANDS`, `crates/vike-config/src/policy.rs` — and re-rendered and
compared byte for byte on every change. The procedures around them are written by hand, because a
generator has nothing to say about the order of the steps or about when NOT to use a skill.

That is also why this table has no total written under it: a hand-maintained count drifts from the
set it counts, so the roster above is rendered from the directories that ship and there is no
second number anywhere to disagree with it.
