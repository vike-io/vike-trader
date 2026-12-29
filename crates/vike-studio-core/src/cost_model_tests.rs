use super::*;

/// The words `NOT_MODELLED` and `WALKFORWARD_FILL_MIX` held as text before they were typed, in that order.
const WORDS_BEFORE: [&str; 5] = [
    "impact — the market_impact slippage model's coefficients are a CALIBRATION, not a venue \
     fact; nothing in a slice implies them, so a strategy that states the model without them runs \
     the published pair. (0047 measured this arm and it did NOT reorder its grid, even at 5,000x.)",
    "risk — the [risk] budget is an operator's, not a property of the data, and its gate REFUSES \
     orders outright: admissibility, which is strictly stronger than re-weighting",
    "resolution — the binary-outcome winners map is a server-side path or a hand-written table, \
     and a path must not cross this wire",
    "snap_to_properties (DTO omission, not a residual) — the PIT instrument grid is server-side \
     already and a boolean would reach it, but none is built: fills are NOT quantized to tick/step \
     and an opening fill below min_qty/min_notional is NOT dropped, so small-size candidates keep \
     trades a real grid would delete",
    "fill mix (walk-forward) — the profile walk-forward counts \
     no fills per out-of-sample window, so this stamp's maker_fills, taker_fills and commissions_paid are \
     0 and measure nothing; the commissions ARE charged and are in the equity curve",
];

/// Every note writes the words its text held, byte for byte, and its code alone renders back to them through the
/// screens' table (decision 0319), so a stamp that carries the id shows what it showed.
#[test]
fn every_note_renders_back_to_the_words_it_held() {
    let notes = [NOT_MODELLED.as_slice(), &[NoteStudioCostModel::WalkforwardFillMix]].concat();
    assert_eq!(notes.len(), NoteStudioCostModelId::ALL.len(), "every variant is pinned");
    for (note, words) in notes.iter().zip(WORDS_BEFORE) {
        assert_eq!(note.to_string(), words, "{note:?}");
        let code =
            vike_errors::ErrorEnum::checked_error(note).expect("a note with no field renders back");
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)).as_deref(),
            Some(words),
            "{note:?} through the table"
        );
    }
}

/// The list is carried, not summarized: every term `0063` ruled on and this run does not
/// price, each naming itself — and no term it DOES price: a slice is charged its stored funding.
#[test]
fn the_not_modelled_list_names_every_unpriced_term() {
    let joined = NOT_MODELLED.map(|note| note.to_string()).join(" | ");
    for term in ["impact", "risk", "resolution", "snap_to_properties"] {
        assert!(joined.contains(term), "the not-modelled list names {term}: {joined}");
    }
    assert!(!joined.contains("funding"), "funding is charged, so it is not listed: {joined}");
}

/// **The two CLASSES stay distinguishable**, because a reader does different things about
/// them: a declared residual is not fixable by widening the wire, while a DTO omission is a
/// boolean nobody has built yet. A list that flattened the two would tell a reader that the
/// instrument grid is as underivable as an impact calibration, which is false — `0063` ruled the
/// information server-side.
///
/// This is the test that goes red when the boolean SHIPS: its row must leave [`NOT_MODELLED`] at
/// the same time, or the stamp starts under-reporting what it priced. `attach_funding`, the other
/// of `0063`'s two, left on 2026-11-08, when every slice started paying its stored funding.
#[test]
fn a_dto_omission_is_labelled_as_one_and_a_residual_is_not() {
    let rows = NOT_MODELLED.map(|note| note.to_string());
    let omissions: Vec<&String> = rows.iter().filter(|e| e.contains("DTO omission")).collect();
    assert_eq!(omissions.len(), 1, "the one boolean 0063 called expressible that is still unbuilt");
    for e in &omissions {
        assert!(
            e.starts_with("snap_to_properties"),
            "an omission row names its boolean first: {e}"
        );
    }
    for e in rows.iter().filter(|e| !e.contains("DTO omission")) {
        assert!(
            e.starts_with("impact") || e.starts_with("risk") || e.starts_with("resolution"),
            "a residual row is one of 0063's three, named first: {e}"
        );
    }
}

/// The mix SUMS across the runs it is fed, because a walk-forward's reported numbers come from
/// several out-of-sample windows.
#[test]
fn the_mix_accumulates_across_runs() {
    let mix_of = |maker_fills, taker_fills| {
        vike_analytics::TradingRecordSource::Backtest(vike_analytics::TradingRecordSimulator {
            maker_fills,
            taker_fills,
            ..Default::default()
        })
    };
    let a = TradingRecord { source: mix_of(2, 3), commissions_paid: 1.5, ..Default::default() };
    let b = TradingRecord { source: mix_of(1, 0), commissions_paid: 0.25, ..Default::default() };
    let mut mix = FillMix::of(&a);
    mix.add(&b);
    assert_eq!(mix.maker_fills, 3);
    assert_eq!(mix.taker_fills, 3);
    assert_eq!(mix.commissions_paid, 1.75);
}
