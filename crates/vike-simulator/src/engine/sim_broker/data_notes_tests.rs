//! Every engine data note renders back to the words its producer's `format!` wrote before it was typed, byte for byte,
//! and its code alone renders back to them through the screens' table (decision 0319): what a summary that carries the
//! id shows.

use std::collections::BTreeSet;

use super::*;

/// `note` is `words`, byte for byte; its line keeps its id, which the table renders back to them.
fn pinned(note: &NoteSimulatorData, words: &str) -> NoteSimulatorDataId {
    assert_eq!(note.to_string(), words, "{note:?}");
    let line = vike_analytics::record::DataWarning::of(note);
    let id = line.note.unwrap_or_else(|| panic!("{note:?} does not render back to {words:?}"));
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &id.code())).as_deref(),
        Some(words),
        "{note:?} through the table"
    );
    note.id()
}

/// Each variant against the old `format!`, at plain values and at a figure's edges (a negative instant, a non-finite
/// or fractional tick, a name with braces).
#[test]
fn every_engine_data_note_renders_back_to_its_words() {
    let mut seen = BTreeSet::new();
    let mut pin = |note: NoteSimulatorData, words: String| {
        seen.insert(pinned(&note, &words).word());
    };
    for (symbol, expiry, underlying, at) in [
        ("BTC-28MAR25-80000-C", 1_743_148_800_000_i64, "BTCUSDT", 1_743_148_860_000_i64),
        ("a {b}", -1, "", i64::MIN),
    ] {
        pin(
            NoteSimulatorData::OptionUnsettled {
                symbol: symbol.to_string(),
                expiry_ms: expiry,
                underlying: underlying.to_string(),
                at,
            },
            format!(
                "{}: expired at {} with no price of its underlying {underlying} by \
                 {at}, so it was NOT settled then; it stays held, marked at its own \
                 last price, until the underlying's first price settles it",
                symbol, expiry
            ),
        );
    }
    type KeptTick = fn(String, f64) -> NoteSimulatorData;
    let kept: [(KeptTick, &str); 6] = [
        (
            |symbol, tick| NoteSimulatorData::KeptTickUndated { symbol, tick },
            "the run reads no dated properties record",
        ),
        (
            |symbol, tick| NoteSimulatorData::KeptTickNoRecordForDates { symbol, tick },
            "no properties record for these dates",
        ),
        (
            |symbol, tick| NoteSimulatorData::KeptTickNoRecordForDays { symbol, tick },
            "no properties record in force when these UTC days began",
        ),
        (
            |symbol, tick| NoteSimulatorData::KeptTickRecordWithoutTick { symbol, tick },
            "the dated record states no tick",
        ),
        (
            |symbol, tick| NoteSimulatorData::KeptTickMixedDates { symbol, tick },
            "no properties record for some of these dates, and the dated record states no tick for the others",
        ),
        (
            |symbol, tick| NoteSimulatorData::KeptTickMixedDays { symbol, tick },
            "no properties record in force when some of these UTC days began, and the dated record states no tick \
             for the others",
        ),
    ];
    for (note, reason) in kept {
        for tick in [0.01, 1.0, 0.000_000_1, f64::NAN] {
            let symbol = "ETHUSDT";
            pin(
                note(symbol.to_string(), tick),
                format!(
                    "{symbol}: the instrument grid this run read carried tick {tick} from the current \
                     instrument list ({reason})"
                ),
            );
        }
    }
    let all: BTreeSet<&str> = NoteSimulatorDataId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(seen, all, "every variant is pinned");
}
