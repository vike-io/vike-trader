use super::*;

/// A tick lane gives back its label and speaks its word; a bar lane has no label and speaks its interval's word.
#[test]
fn a_lane_gives_back_its_label_and_speaks_its_word() {
    for label in StreamLabel::ALL {
        assert_eq!(DataLane::Tick(label).label(), Some(label));
        assert_eq!(DataLane::Tick(label).to_string(), label.word());
    }
    for word in ["1m", "1M", "60t", "funding"] {
        let lane = DataLane::Bars(BarInterval::from_word(word).expect("an interval word"));
        assert_eq!(lane.label(), None, "{word}");
        assert_eq!(lane.to_string(), word);
    }
}
