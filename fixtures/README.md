# Golden parity fixtures

The FROZEN oracle for the Rust port. Each round (`r0/`–`r6/`) was exported from the Python app
(vike-trader-app) while it was still the source of truth. The exporters
(`scripts/export_r0_fixtures.py` through `scripts/export_r6_fixtures.py`) were deleted with
the Python purge (commit 751de662), so **the committed bytes in this tree are the only
oracle** — regeneration is not a supported operation, and a changed fixture byte is a changed
contract, not a refresh. Each exporter-generated file carries a `manifest`;
`manifest.source_sha` is recorded provenance (the oracle SHA the export ran at) — a few
consumers assert it is present, none compares it to a pinned value.

Floats are IEEE-754 hex bit patterns — `"3ff0000000000000"` is 1.0 — decoded by
`crates/vike-model/src/lib.rs`'s `f64_from_hex_bits`. Parity tiers: pure
{+, −, ×, ÷, sqrt, abs, compare} paths assert **bit-identical** results;
erf/exp/log-derived outputs (`crates/vike-options`) gate at ≤1e-12 relative.
**Never widen a tolerance to make a test pass** — investigate the divergence.

Every file in this tree has a consumer or a written row in
`crates/vike-ops/tests/venues/fixture_consumption_gate.rs`'s `ORPHANED_EXCEPTIONS`; that gate fails CI
on any other fixture. It reads the `.rs` files under `crates/`, not this table, so a new directory
needs its row here by hand:

| dir | consumed by |
|---|---|
| `r0/` | `crates/vike-model/tests/fill_parity.rs` (compute_fill), `crates/vike-execution/tests/parity/account_parity.rs` (account_scenarios), `crates/vike-execution/tests/parity/cross_venue_equity_parity.rs` (portfolio_scenario) |
| `r1/` | `crates/vike-simulator/tests/parity/r1_parity.rs` — broker_sim, order_fill_price, order_fill_price_granular, fill_models, fill_resolution, consolidators; linked into the grouped `--test integration` binary by `crates/vike-simulator/tests/integration.rs` |
| `r3/` | `crates/vike-simulator/tests/parity/r3_parity.rs` (fastsim_portfolio — the portfolio kernel; the single-asset kernel and its fixture left with the engine unification) |
| `r4/` | `crates/vike-simulator/tests/parity/r4_parity.rs` (mse_runs — StrategyEngine golden runs; same grouped binary) |
| `r5/` | `crates/vike-execution/tests/parity/r5_parity.rs` (fsm, risk, order client id, bus, hub) + `crates/vike-core/tests/runtime_smoke/headless_path.rs` (hub, replayed through the runtime channels) |
| `r6/` | `crates/bridges/binance/tests/offline/r6_binance_parity.rs` (signer, format, mapper, reconcile), `offline/r6_binance_userdata.rs` (ws_auth), `offline/r6_binance_perp_parity.rs` (perp), `crates/bridges/bybit/tests/offline/r6_bybit_parity.rs` (bybit), `crates/bridges/okx/tests/offline/r6_okx_parity.rs` (okx), `crates/bridges/deribit/tests/offline/r6_deribit_parity.rs` (deribit) |
| `recon/` | `crates/vike-execution/tests/recon/reconcile_fixtures.rs`'s `reconcile_golden_fixtures` — auto-discovers every `fixtures/recon/<scenario>/` directory. Hand-written scenarios, not exporter output: no `manifest`, and NEW scenarios may be added (that is authoring a new expectation, not regenerating an oracle) |
| `datahub_wire/` | Wire goldens (below). The `v7_backtest_plane_*.jsonl` pair and the two `v7_wrong_plane_refusals_*.jsonl` files freeze, as exact bytes, what a move of the backtest protocol must not change: `crates/vike-backtesthub-client/tests/backtest_plane_wire_pin.rs`, and the refusals in `crates/vike-datahub/tests/default_build/plane_split.rs` and `crates/vike-backtesthub/tests/backtest_plane.rs`. The `v7_paramscan_rename_*.frames` pair (length-prefixed binary frames) ⇒ `crates/vike-backtesthub-client/tests/wire_tag_fixtures.rs`. The rest are `v1_*.jsonl` pairs, one JSON frame BODY per line: `v1_strat_*` (the strategy lane: `StrategyOpen`, `StrategyOpened` and the lane's verbs) ⇒ `crates/vike-datahub-client/tests/strategy_lane_wire.rs`; `v1_options_refresh_*` ⇒ `crates/vike-datahub-client/tests/options_chain_negotiation.rs`; the four `v1_execution_stream_*` files ⇒ `crates/vike-datahub-client/tests/execution_stream_wire.rs`; `v1_execution_series_*` ⇒ `crates/vike-datahub-client/tests/exec_history_negotiation.rs`; `v1_lists_*` ⇒ `crates/vike-datahub-client/tests/lists_wire.rs`; `v1_market_data_quotes_*` ⇒ `crates/vike-datahub-client/tests/market_data_negotiation.rs`. The strategy-lane and execution-stream suites refuse a variant that ships without its golden line |
| `gatewayhub_wire/` | Wire goldens (below): `v1_requests`, `v1_responses`, `v1_feed_down`, `v1_trade_up` and `v1_trade_down` (`.jsonl`, one JSON frame BODY per line) ⇒ `crates/vike-gatewayhub-client/tests/wire_tag_fixtures.rs`, whose coverage check refuses a wire-enum variant no golden carries. The trade pair is also read by `crates/vike-gatewayhub-client/tests/compact_frames.rs` and `crates/vike-gatewayhub-client/tests/trade/lease_codec.rs`, and `v1_trade_down.jsonl` by `crates/vike-tradehub-client/tests/venue_read_negotiation.rs` |
| `stream_wire/` | Wire goldens (below): `v1_stream_up.jsonl` / `v1_stream_down.jsonl` ⇒ `crates/vike-market-stream/tests/stream_tag_fixtures.rs` (with the same coverage check); `v1_binary_ticks.tsv` (a hex binary body and the same frame as JSON per line) ⇒ `crates/vike-market-stream/src/binary_ticks_tests.rs` |
| `hyperliquid_signed/` | TWO files of OPPOSITE kinds. `signed_payloads.json` ⇒ `crates/bridges/hyperliquid/tests/signed_payload_fixtures.rs` — ⚠ a STABILITY witness, not an oracle at all, and the one entry in this table that says so on its own face: those `/exchange` bodies were RECORDED from this implementation because neither official Hyperliquid SDK publishes a test vector for `usdClassTransfer` or `approveBuilderFee`. It proves the signed payload did not change; it does not prove it was ever right. `venue_certified_user_signed.json` ⇒ `crates/bridges/hyperliquid/tests/hyperliquid_venue_certified_vectors.rs` — the opposite: `(key, nonce, action) -> signature` triples HYPERLIQUID ITSELF confirmed on testnet, by naming back the address it recovered from each exact signature, and each stored with the date, that address and the venue's verbatim reply. A user-signed action carries no sender field, so that echo is an ECDSA recovery over the venue's OWN EIP-712 digest and the match certifies the whole typed-data construction. ⚠ Its provenance is the PERISHABLE kind — authoritative because the venue confirmed it once, not because anyone published it — so the no-regeneration rule above is not merely as strict here, it is the only thing keeping it a correctness gate: a value refreshed from our own output silently becomes a stability pin. Only another testnet run can move one |
| `hl_cohort/` | ⚠ a different, LIVE oracle — not part of the frozen set above; see below. `loader.json` and the README beside it are consumed by `crates/vike-backfill/tests/vikedata_loader_parity.rs`; the other two exports have NO in-repo consumer since 2026-08-25 and each carries an `ORPHANED_EXCEPTIONS` row |


⚠ **`fixtures/hl_cohort/` is not frozen and is not the retired vike-trader-app oracle.** Its three
files (`loader.json`, `features.json`, `signal.json`) come from a SEPARATE, still-live source that
the Python purge (`751de662`) never touched; none of the "frozen oracle" rules above apply to it, and
`fixtures/hl_cohort/README.md` is the authority on that source and the export command. The
feature-matrix and signal exports lost their in-repo consumer when `crates/vike-research/` dissolved
on 2026-08-25; they stay committed as the only version-controlled copy, each with a written
`ORPHANED_EXCEPTIONS` row that gives the reason. `loader.json` kept its consumer
(`crates/vike-backfill/tests/vikedata_loader_parity.rs`) because
`docs/decisions/0029-a-study-reads-the-store-never-a-vendor-api.md` moved its subject (label
normalisation, the junk filters, the notional snap) into the collector.

There is no `r2/`: its consumer left when `SingleSymbolEngine` was retired (commit 2d821d5f),
and the orphaned files were deleted rather than left to read as coverage.

**The wire goldens** (`datahub_wire/`, `gatewayhub_wire/`, `stream_wire/`) are neither the retired
Python oracle nor a value comparison: they hold the hub protocols' own bytes, in this build's tags.
The serde tags ARE the wire, and a rename compiles clean and passes every round trip because both
ends move together; the goldens live HERE, outside `crates/`, so a rename pass over the source
cannot move a pin and its expectation in one edit. A changed line is a changed protocol. The tag
suites assert a SUBSET (an additive field passes, a renamed key never does); `backtest_plane_wire_pin.rs`
asserts exact strings because it guards a move. The `v7_paramscan_rename_*.frames` pair was a capture
of a pre-rename peer until the owner's ruling 20 put `paramscan` on the wire and re-recorded it once
(`crates/vike-backtesthub-client/tests/wire_tag_fixtures.rs`'s module doc).

## Owner-ruled corrections

A frozen byte changes only when the owner rules that the oracle pinned a bug. Each such value is
changed ALONE (no other byte of its file moves), its old bits are kept in a `*_ruling` key beside
it, and it gets a row here. Nothing else in this tree may be "corrected".

| file, scenario, field | was → is | ruling |
|---|---|---|
| `r5/hub.json`, `lifecycle_full`, `expect.total_exposure` | `405939999999999a` (100.9) → `407f880000000000` (504.5) | owner 2026-11-09: the fixture pinned a bug, `\|size\|·mark` without the contract unit (the scenario runs at multiplier 5, and its own `equity_all` already counts it); corrected to `ContractValue::gross_notional`, as `crates/vike-execution/src/execution_engine/queries.rs`'s `total_exposure` now computes it. The r5 parity test (`crates/vike-execution/tests/parity/r5_parity.rs`) is its only reader. |
| `r5/risk.json`, `cases[15]`, `price` | `40646570a3d70a3e` (163.17000000000002) → `40646570a3d70a3d` (163.17) | P5.1 point 2, below |
| `r5/risk.json`, `cases[21]`, `qty` | `4066033333333334` (176.10000000000002) → `4066033333333333` (176.1) | P5.1 point 2, below |
| `r5/risk.json`, `cases[27]`, `qty` | `405ca66666666667` (114.60000000000001) → `405ca66666666666` (114.6) | P5.1 point 2, below |
| `r5/risk.json`, `cases[41]`, `price` | `4060766666666667` (131.70000000000002) → `4060766666666666` (131.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[57]`, `price` | `4055666666666667` (85.60000000000001) → `4055666666666666` (85.6) | P5.1 point 2, below |
| `r5/risk.json`, `cases[57]`, `qty` | `407cfb3333333334` (463.70000000000005) → `407cfb3333333333` (463.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[58]`, `price` | `405a3f5c28f5c290` (104.99000000000001) → `405a3f5c28f5c28f` (104.99) | P5.1 point 2, below |
| `r5/risk.json`, `cases[61]`, `qty` | `404cff5c28f5c290` (57.995000000000005) → `404cff5c28f5c28f` (57.995) | P5.1 point 2, below |
| `r5/risk.json`, `cases[64]`, `price` | `4065d66666666667` (174.70000000000002) → `4065d66666666666` (174.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[75]`, `qty` | `402c666666666667` (14.200000000000001) → `402c666666666666` (14.2) | P5.1 point 2, below |
| `r5/risk.json`, `cases[80]`, `price` | `4058e66666666667` (99.60000000000001) → `4058e66666666666` (99.6) | P5.1 point 2, below |
| `r5/risk.json`, `cases[95]`, `qty` | `4075eb3333333334` (350.70000000000005) → `4075eb3333333333` (350.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[110]`, `qty` | `406c366666666667` (225.70000000000002) → `406c366666666666` (225.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[111]`, `qty` | `406d166666666667` (232.70000000000002) → `406d166666666666` (232.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[121]`, `qty` | `4078a33333333334` (394.20000000000005) → `4078a33333333333` (394.2) | P5.1 point 2, below |
| `r5/risk.json`, `cases[139]`, `qty` | `4069766666666667` (203.70000000000002) → `4069766666666666` (203.7) | P5.1 point 2, below |
| `r5/risk.json`, `cases[146]`, `qty` | `402d333333333334` (14.600000000000001) → `402d333333333333` (14.6) | P5.1 point 2, below |
| `r5/risk.json`, `cases[153]`, `price` | `4054b66666666667` (82.85000000000001) → `4054b66666666666` (82.85) | P5.1 point 2, below |
| `r5/risk.json`, `cases[156]`, `qty` | `40730e6666666667` (304.90000000000003) → `40730e6666666666` (304.9) | P5.1 point 2, below |
| `r5/risk.json`, `cases[175]`, `price` | `405ef33333333334` (123.80000000000001) → `405ef33333333333` (123.8) | P5.1 point 2, below |
| `r5/risk.json`, `cases[224]`, `qty` | `40716204189374bd` (278.12600000000003) → `40716204189374bc` (278.126) | P5.1 point 2, below |
| `r5/risk.json`, `cases[233]`, `qty` | `405264dd2f1a9fbf` (73.57600000000001) → `405264dd2f1a9fbe` (73.576) | P5.1 point 2, below |
| `r5/risk.json`, `cases[239]`, `qty` | `4072f66666666667` (303.40000000000003) → `4072f66666666666` (303.4) | P5.1 point 2, below |
| `r5/risk.json`, `rounding` row `0.35` on step `0.1`, `result` | `3fd3333333333334` (0.30000000000000004) → `3fd3333333333333` (0.3) | P5.1 point 2, below |
| `r5/risk.json`, `rounding` row `0.35` on step `0.1`, `result` | `3fd3333333333333` (0.3) → `3fd999999999999a` (0.4) | «ничья (б)», below (after P5.1 point 2) |
| `r5/hub.json`, `normalization`, `expect.submissions[1]` qty (`n2`) | `3fd3333333333334` (0.30000000000000004) → `3fd3333333333333` (0.3) | P5.1 point 2, below (old bits in `expect.submissions_ruling`) |
| `r5/hub.json`, `normalization`, `expect.submissions[1]` qty (`n2`) | `3fd3333333333333` (0.3) → `3fd999999999999a` (0.4) | «ничья (б)», below (after P5.1 point 2; old bits in `expect.submissions_ruling`) |
| `r4/mse_runs.json`, `rotation`, `result` | `equity_curve` 233 of 400 points (≤ 4 ulp), `per_symbol_pnl` 4 of 5, `trades` 32 of 49 (`size` 30, `pnl` 30, `fees` 31, `entry_price`/`mae`/`mfe` 7); `final_equity` unchanged | «одна формула», below |
| `r4/mse_runs.json`, `brackets_granular`, `result` | `final_equity` `40cd3f9275bd14ff` → `40cd3f9275bd1502` (3 ulp), `equity_curve` 314 of 350 points (≤ 4 ulp) | «одна формула», below |
| `r4/mse_runs.json`, `gated`, `result` | `final_equity` `40c20b463d1a8928` → `40c20b463d1a8929` (1 ulp), `equity_curve` 250 of 300 points (≤ 3 ulp) | «одна формула», below |
| `r4/mse_runs.json`, `caps_sizers_mask`, `result` and `dropped` | `final_equity` `40bf5894c28c474c` → `40bf5894c28c474f` (3 ulp), `equity_curve` 299 of 320 points (≤ 5 ulp), `dropped` 11 of 15 rows (size and weight) | «одна формула», below |
| `r4/mse_runs.json`, `tick_pair`, `result` | `final_equity` `40d386555689a599` → `40d386555689a59a` (1 ulp), `equity_curve` 2909 of 3000 points (≤ 3 ulp) | «одна формула», below |
| `r4/mse_runs.json`, `ledger_mirror`, `result` and `account` | `equity_curve` 186 of 380 points (≤ 2 ulp), `per_symbol_pnl` 3 of 5, `trades` 24 of 44 (`size` 23, `pnl` 24, `fees` 21, `entry_price`/`mae`/`mfe` 4); the mirror's `balance` (1 ulp), `realized_pnl` (2 ulp), `fees_paid` (1 ulp), `positions[0].average_price`; `final_equity` and `equity_all_seed` unchanged | «одна формула», below |
| `r3/fastsim_portfolio.json`, `s3_rb8`, `result` | `final_equity` `40e64236af23fcf4` → `40e64236af23fcf6` (2 ulp), `equity_curve` 553 of 600 points (≤ 9 ulp), `trades` 63 of 67 (`size` 62, `pnl` 63, `fees` 63, `entry_price` 2) | «одна формула», below |
| `r3/fastsim_portfolio.json`, `s10_rb21`, `result` | `final_equity` `40e6736e4eb3fa96` → `40e6736e4eb3fa89` (13 ulp), `equity_curve` 546 of 600 points (≤ 15 ulp), `trades` 102 of 121 (`size` 97, `pnl` 97, `fees` 98, `entry_price` 12) | «одна формула», below |
| `r3/fastsim_portfolio.json`, `s5_every_bar`, `result` | `final_equity` `40d5a433d1c2f84a` → `40d5a433d1c2f862` (24 ulp), `equity_curve` 577 of 600 points (≤ 27 ulp), `trades` 1009 of 1058 (`size` 999, `pnl` 996, `fees` 997, `entry_price` 58) | «одна формула», below |
| `r4/mse_runs.json`, `tick_pair`, `params` and `result` | `params.seed_bar_interval_ms` added (`10000`); `result` whole: `final_equity` `40d386555689a59a` (19993.33340684101) → `40d387c8d4d8ff93` (19999.13799118956), `trades` 42 → 12, `equity_curve` 2956 of 3000 points (its times unchanged), `per_symbol_pnl` both symbols; the old `result` whole in `result_ruling` | «В3 эталон б», below |
| `r4/mse_runs.json`, `gated`, `dropped` | all 105 reason words `market` → `market: not enough cash` (words only: no symbol, size, weight or `result` value moves); the old list whole in `dropped_ruling` | «слова ворот», below |
| `r4/mse_runs.json`, all six scenarios, `result.trades[*]` `mae` and `mfe` | `mae` 181 of 185 (173 negative → positive, 43 of them larger by the exit bar; `tick_pair` 8 zero → positive), `mfe` 41 of 185 (all larger: 36 by the exit bar, `tick_pair` 5 zero → positive); no other value; each scenario's old list whole in `result.trades_ruling` | «общий MAE/MFE», below |
| `r5/risk.json`, `cases[2]`, `price` | `4057e1eb851eb852` (95.53) → `4057e147ae147ae1` (95.52) | F1, below |
| `r5/risk.json`, `cases[15]`, `price` | `40646570a3d70a3d` (163.17) → `4064651eb851eb85` (163.16) | F1, below (after P5.1 point 2) |
| `r5/risk.json`, `cases[21]`, `price` | `4062cd1eb851eb85` (150.41) → `4062cd70a3d70a3d` (150.42) | F1, below |
| `r5/risk.json`, `cases[24]`, `price` | `4061523d70a3d70a` (138.57) → `4061528f5c28f5c3` (138.58) | F1, below |
| `r5/risk.json`, `cases[34]`, `price` | `406209999999999a` (144.3) → `4062066666666666` (144.2) | F1, below |
| `r5/risk.json`, `cases[37]`, `price` | `405f800000000000` (126.0) → `405fa00000000000` (126.5) | F1, below |
| `r5/risk.json`, `cases[41]`, `price` | `4060766666666666` (131.7) → `4060733333333333` (131.6) | F1, below (after P5.1 point 2) |
| `r5/risk.json`, `cases[61]`, `price` | `4066a9999999999a` (181.3) → `4066a66666666666` (181.2) | F1, below |
| `r5/risk.json`, `cases[69]`, `price` | `4051200000000000` (68.5) → `4051400000000000` (69.0) | F1, below |
| `r5/risk.json`, `cases[87]`, `price` | `4058400000000000` (97.0) → `4058600000000000` (97.5) | F1, below |
| `r5/risk.json`, `cases[94]`, `price` | `4050a00000000000` (66.5) → `4050800000000000` (66.0) | F1, below |
| `r5/risk.json`, `cases[103]`, `price` | `4065f00000000000` (175.5) → `4065e00000000000` (175.0) | F1, below |
| `r5/risk.json`, `cases[109]`, `price` | `4055600000000000` (85.5) → `4055800000000000` (86.0) | F1, below |
| `r5/risk.json`, `cases[110]`, `price` | `4052800000000000` (74.0) → `4052a00000000000` (74.5) | F1, below |
| `r5/risk.json`, `cases[118]`, `price` | `4068d00000000000` (198.5) → `4068e00000000000` (199.0) | F1, below |
| `r5/risk.json`, `cases[121]`, `price` | `4055c00000000000` (87.0) → `4055a00000000000` (86.5) | F1, below |
| `r5/risk.json`, `cases[146]`, `price` | `405aa00000000000` (106.5) → `405aa66666666666` (106.6) | F1, below |
| `r5/risk.json`, `cases[154]`, `price` | `4063dc28f5c28f5c` (158.88) → `4063dbd70a3d70a4` (158.87) | F1, below |
| `r5/risk.json`, `cases[162]`, `price` | `4057c00000000000` (95.0) → `4057a00000000000` (94.5) | F1, below |
| `r5/risk.json`, `cases[171]`, `price` | `405d3b851eb851ec` (116.93) → `405d3ae147ae147b` (116.92) | F1, below |
| `r5/risk.json`, `cases[172]`, `price` | `4059f0a3d70a3d71` (103.76) → `4059f00000000000` (103.75) | F1, below |
| `r5/risk.json`, `cases[175]`, `price` | `405ef33333333333` (123.8) → `405eeccccccccccd` (123.7) | F1, below (after P5.1 point 2) |
| `r5/risk.json`, `cases[193]`, `price` | `40577851eb851eb8` (93.88) → `405777ae147ae148` (93.87) | F1, below |
| `r5/risk.json`, `cases[196]`, `price` | `4066700000000000` (179.5) → `40666ccccccccccd` (179.4) | F1, below |
| `r5/risk.json`, `cases[198]`, `price` | `4059800000000000` (102.0) → `4059600000000000` (101.5) | F1, below |
| `r5/risk.json`, `cases[209]`, `price` | `40643a3d70a3d70a` (161.82) → `40643a8f5c28f5c3` (161.83) | F1, below |
| `r5/risk.json`, `cases[215]`, `price` | `4056800000000000` (90.0) → `4056a00000000000` (90.5) | F1, below |
| `r5/risk.json`, `cases[217]`, `price` | `406299999999999a` (148.8) → `4062966666666666` (148.7) | F1, below |
| `r5/risk.json`, `cases[234]`, `price` | `4065100000000000` (168.5) → `4065000000000000` (168.0) | F1, below |
| `r5/risk.json`, `cases[241]`, `price` | `4063400000000000` (154.0) → `40633fae147ae148` (153.99) | F1, below |
| `r5/risk.json`, `cases[243]`, `price` | `40637147ae147ae1` (155.54) → `406371999999999a` (155.55) | F1, below |
| `r5/risk.json`, `cases[249]`, `price` | `4056e00000000000` (91.5) → `4056d9999999999a` (91.4) | F1, below |

**P5.1 point 2 (owner 2026-11-13, the 25 rows marked "P5.1 point 2").** The order snap
(`crates/vike-model/src/scalar.rs`'s `round_to_step`, under the risk gate's `round_to`) now reads its tick count back through
`vike_marketdata::TickFraction`, the rule `L2Book` reads its levels by, so a snapped price or size is the double nearest
its decimal and the same number the book names at that level. The oracle held `count * step`, which sits one ulp off
the decimal for these 25 values (each moved by exactly 1 ulp, every one to the shorter decimal; no verdict, reason or
state of any r5 case moved). The owner allowed them as corrections value by value; each value's old bits are in a
`*_ruling` key beside it (`price_ruling`, `qty_ruling`, `result_ruling`; the hub's submission sits in an array, so its
key is `expect.submissions_ruling`). No tolerance was widened: `assert_bits` still compares bits.

**«одна формула» (owner 2026-12-01, the nine rows marked so).** The backtest engine, the vector kernel and the live
core compute an account's equity by ONE law, `crates/vike-execution/src/account.rs`'s `delta_equity`: the seed, plus the
balance (every fee out and funding in, in event order), plus the realized PnL (in fill order), plus the open book's
unrealized PnL summed by `compensated_sum` in first-fill order. The oracle summed the engine's cash ledger and its
holdings at their price (the kernel naively), which is the same number rounded along another path, so a backtest and a
paper mount of one book read different last bits (9988.046000000002 against 9988.046). Every curve point and final
equity moved by a few ulp; a run that SIZES from its equity (`rotation`, `ledger_mirror`, `caps_sizers_mask`'s dropped
rows, every r3 run) moved its order sizes by as much, and every number folded from them with it; no count, time,
symbol, verdict or reason moved. The owner allowed the re-freeze whole. Each moved value keeps its old bits in a
`*_ruling` key beside it: a scalar's beside the scalar (`final_equity_ruling`, a trade's `size_ruling`, the mirror's
`balance_ruling`), a list's whole old list beside the list (`equity_curve_ruling`, `dropped_ruling`), and
`per_symbol_pnl_ruling` holds the old bits of the symbols that moved. No tolerance was widened: both suites still
compare bits.

**«В3 эталон б» (owner 2026-12-02, the row marked so).** A tick run's warm-up counts the bars its clock closes, one rule
everywhere, as a live mount's (`crates/vike-simulator/src/engine/run_ticks.rs`'s module doc). `tick_pair` replayed its
quotes with no bars, and the oracle counted `TickPairMse`'s warm-up of 40 in quotes; with no bar there is nothing left
to count. So the run is now handed its quotes' mids consolidated into bars, as the harness seeds a tape with no trade
(`crates/vike-simulator/tests/parity/r4_parity.rs`'s `mse_runs_bit_parity`), at the length the fixture names in
`params.seed_bar_interval_ms`: 10 seconds, the coordinator's decision under that ruling. At the harness's default of a
minute, the 32.8-minute tape gives about 33 bars, fewer than the warm-up of 40, and the row would freeze to no trade and
a flat curve; at 10 seconds it gives about 197 and trades from its seventh minute. The default is unchanged. The test
asserts the row still trades and its curve moves, so a later length cannot freeze it vacuous. The run's whole old
`result`, with its «одна формула» `*_ruling` keys inside, is kept in `result_ruling` beside the new one. No tolerance
was widened.

**«слова ворот» (owner 2026-12-21, the row marked so).** The bar lane's four gates (the open-position cap, the long cap,
the short cap, the shared-cash pre-check) had one id and said only the order kind; each has its own id now and says its
gate after the kind (`vike_model::RefusalBacktestOrder::GateOpenCap` and its three, `crates/vike-model/src/orders/drop.rs`).
`gated` runs the cash gate alone (`cash_gate`, no caps), so its 105 dropped orders are all the cash gate's: each reason word
`market` is now `market: not enough cash`. Nothing but those words moved: the 105 symbols, sizes and weights, the run's whole
`result` and every other scenario are byte-identical (a `jq` comparison of the two documents with `gated`'s lists removed,
and a byte compare of the file around the list). The old list is whole in `dropped_ruling` beside the new one. No
tolerance was widened. `caps_sizers_mask`'s drops are all `volume_cap`, not a gate's, and did not move.

**«общий MAE/MFE» (owner 2026-12-21, «refactor it», the row marked so).** The simulator's mae/mfe moved to the shared
`vike_analytics::excursions::mae_mfe` (a non-negative sign, exit bar included); those two columns were re-frozen;
nothing else. The simulator now measures each closed trade after the run over its slot's bars from entry
to exit, both included, on the trade's own side (`crates/vike-simulator/src/engine/sim_broker/fills.rs`'s
`measure_excursions`), where its own copy kept a running low and high from the open to the bar before the exit and
signed the adverse one negative. So every bar-lane MAE turned positive (130 the same magnitude, 43 larger: the exit bar
fell further), 36 MFEs grew by the exit bar's high, and `tick_pair`, whose tick lane never tracked an extreme, reads its
bars now (8 MAEs and 5 MFEs off zero). The rewrite is `json.dumps(indent=1)` of the parsed document, which reproduces
the old file byte for byte, with only those 370 strings set. As «одна формула» keeps a list's, each scenario's whole
old `trades` list is kept in `result.trades_ruling` beside the new one, so the old sign of every trade (its «одна
формула» `mae_ruling`/`mfe_ruling` keys inside) stays readable. The proof: parsed, with the six `trades_ruling` lists
removed and `mae`/`mfe` masked, the new document equals the old; each `trades_ruling` list equals the trades `main` held
before the change; and the run that printed the new values asserted every other field of all six scenarios (curves,
equities, trades, drops, the mirror's account) bit for bit. `tick_pair`'s `result_ruling` is history and did not move. No tolerance was
widened: the r4 gate still compares both columns' bits.
**F1 (owner 2026-12-21, the 32 rows marked "F1").** The risk gate puts a LIMIT's price on the tick in the trader's
favour, a buy down and a sell up (`crates/vike-risk/src/gate.rs`'s `check_inner`, through `vike_model::snap_limit`, the rule
a stop-limit's trigger already took). The oracle rounded it to the nearest tick, half-even, which can put a buy above
the price its author stated. These 32 admitted limit cases lay between two ticks on the side the nearest tick took the
other way, and each price moved by exactly one tick. The new bits come from the gate itself, run over the whole file;
every other case's verdict, reason, price and qty is bit-identical. `r5/hub.json`'s `normalization` submissions sit on
half-ticks that both rules round alike, so they did not move. Each moved price keeps its old bits in the `price_ruling`
key beside it. Cases 15, 41 and 175 already held P5.1's there, and their key now states both rulings in turn. No
tolerance was widened: `assert_bits` still compares bits.

**«ничья (б)» (owner 2026-12-22, «Я за (б). yes», the two rows marked so;
`docs/decisions/0346-float-dust-is-one-guard-a-size-from-money-a-cap-and-a-tie-read-it.md`).** A tie is judged on the
GUARDED count, half to even (`crates/vike-model/src/scalar.rs`'s `round_to_step`): 0.35 on a step of 0.1 is
`3.4999999999999996` steps in f64, float dust under the half, so it is the tie 3.5 and goes to the even 4, 0.4; the oracle
rounded the raw count down to 0.3. The same tie is pinned twice, and these TWO values moved, by the owner's decision:
the `r5/risk.json` `rounding` row, and the `r5/hub.json` `normalization` submission `n2` (a sell of 0.35 on a lot of
0.1, sent as 0.4). No other `rounding` row, no other submission, and no case's verdict, reason, price or qty in `r5/`,
moved. Each value's `*_ruling` key held P5.1's bits and now states both rulings in turn. No tolerance was widened:
`assert_bits` still compares bits.

NOTE (hard-won): CPython ≥3.12 builtin `sum()` over floats is **Neumaier-compensated** — ported
sites use `vike_math::summation::compensated_sum` (`crates/vike-math/src/summation.rs`), while Python's explicit `+=`
loops stay naive folds. Mirror per-site; a blanket choice diverges either way.
