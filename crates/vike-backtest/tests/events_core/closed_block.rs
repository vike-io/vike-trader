//! **The closed-trade block of a run on the core, pinned to the bit**: each case's `TradingRecord::closed_trades` and
//! round trips (`TradingRecord::trades`), each `Debug` (every f64 to the bit) hashed, held to the digests its base
//! printed before the block was built once (`crates/vike-backtest/src/run/core_route/record.rs`'s `closed_block`).
//! A change to how the block or the round trips are built leaves every digest as it was; a digest that moves is a
//! number of the report that moved, never a pin to re-bless.

use super::conversion::{converted_run, store_with_pair, weekend};
use super::detail::{detail_store, with_detail};
use super::*;

/// One case's two digests: its block's and its round trips'.
fn digests(record: &TradingRecord) -> (String, String) {
    let hash = |text: String| vike_utility::fnv::fnv1a64_hex(text.as_bytes());
    (hash(format!("{:?}", record.closed_trades)), hash(format!("{:?}", record.trades)))
}

/// Every case, run on the core: one slot, its commission, one slot adding to its position at a stated risk-free rate,
/// three slots adding to theirs, two mounts on one slot, a yen cross booked through its pair, a detail tape.
fn cases() -> Vec<(&'static str, TradingRecord)> {
    let core = EventsEngine::Core;
    let run = |text: String, store| run_backtest(&probe_profile(&text), store).expect("it runs");
    let one = ["BTCUSDT"];
    let n = 3_000;
    let shared = [
        probe_mount("BTCUSDT", "golden-shared-a", "pyramid"),
        probe_mount("BTCUSDT", "golden-shared-b", "pyramid"),
    ]
    .concat();
    let rate = "[report]\nrisk_free_rate = 0.05\n";
    let pair = store_with_pair(&["BTCJPY"], 2_000, "USDJPY", 1.0, weekend);
    vec![
        (
            "single",
            run(probe_text(core, &one, n, "golden-single", "cross", ""), hourly_store(&one, n)),
        ),
        (
            "single-commission",
            run(
                with_commission(&probe_text(core, &one, n, "golden-commission", "cross", "")),
                hourly_store(&one, n),
            ),
        ),
        (
            "pyramid-risk-free-rate",
            run(
                with_commission(&probe_text(core, &one, n, "golden-rate", "pyramid", rate)),
                hourly_store(&one, n),
            ),
        ),
        (
            "pyramid-folio",
            run(
                with_commission(&probe_text(core, &FOLIO, n, "golden-folio", "pyramid", "")),
                hourly_store(&FOLIO, n),
            ),
        ),
        (
            "shared-slot",
            run(probe_text_of(core, &one, 2_000, &shared, ""), hourly_store(&one, 2_000)),
        ),
        ("converted", converted_run(core, "golden-converted", &["BTCJPY"], "JPY", "USDJPY", pair)),
        (
            "detail",
            run(
                with_detail(&probe_text(core, &one, 1_000, "golden-detail", "cross", "")),
                detail_store(&one, 1_000),
            ),
        ),
    ]
}

/// Each case's digests as its base printed them (`ae6f4981bb`, the block's code as on `8e65e2a95f`): (case, block,
/// round trips).
const PINNED: [(&str, &str, &str); 7] = [
    ("single", "281e5d9fa456169a", "10fd5bf3742447f0"),
    ("single-commission", "3a08e1c3d1df6493", "fc6f2c11cdcfaea1"),
    ("pyramid-risk-free-rate", "bfa94adbe619c662", "22346b4842aef41f"),
    ("pyramid-folio", "6a0ecff3a0966411", "bfe49f7c3695df6c"),
    ("shared-slot", "09a626c8fa587341", "2a1e4e7079450fef"),
    ("converted", "91ad764b0c3371f3", "31318bff0e6b2df8"),
    ("detail", "ca6979a9b99004db", "c6617d4d8c57ed35"),
];

#[test]
fn the_closed_trade_block_of_a_core_run_is_its_bases_to_the_bit() {
    let mut moved = Vec::new();
    for ((name, record), (pinned, block, trades)) in cases().iter().zip(PINNED) {
        assert_eq!(*name, pinned, "the cases and their pins are in one order");
        let closed = record.closed_trades.as_ref().expect("the block is on by default");
        assert!(
            closed.all.trades > 0 && !record.trades.is_empty(),
            "{name}: the run closed trades"
        );
        let now = digests(record);
        if now != (block.to_string(), trades.to_string()) {
            moved.push(format!("(\"{name}\", \"{}\", \"{}\"),", now.0, now.1));
        }
    }
    assert!(moved.is_empty(), "the digests moved; now:\n{}", moved.join("\n"));
}
