use super::*;
use crate::{AccountTier, OrderStatus, Venue};

/// A known word reads as its value and writes back the bytes it came in; an unknown one is kept, written back as it
/// came, and is never a known value.
#[test]
fn a_word_reads_as_its_value_and_an_unknown_one_is_kept_as_itself() {
    let known: Named<Venue> = serde_json::from_str(r#""binance""#).unwrap();
    assert_eq!(known, Named::Known(Venue::Binance));
    assert_eq!(serde_json::to_string(&known).unwrap(), r#""binance""#);

    let unknown: Named<Venue> = serde_json::from_str(r#""kalshi""#).unwrap();
    assert_eq!(unknown, Named::Unknown(Symbol::new("kalshi")));
    assert_eq!(unknown.get(), None);
    assert_eq!(unknown.to_string(), "kalshi");
    assert_eq!(serde_json::to_string(&unknown).unwrap(), r#""kalshi""#);
    assert_ne!(unknown, Named::Known(Venue::Binance));
    assert_eq!(unknown, Named::from_word("kalshi"), "two unknown words compare as their text");

    assert!(serde_json::from_str::<Named<Venue>>("7").is_err(), "a number is no word");
}

/// A status reads its FSM word and writes it back; the Debug spelling a node of the names form wrote (`Accepted`) left
/// with protocol 6 and reads as a word this build does not know, kept as it came, never another status.
#[test]
fn a_status_reads_and_writes_the_fsm_word_alone() {
    for status in [OrderStatus::Accepted, OrderStatus::PartiallyFilled, OrderStatus::Released] {
        let fsm: Named<OrderStatus> = Named::from_word(status.as_str());
        assert_eq!(fsm, Named::Known(status));
        assert_eq!(fsm.to_string(), status.as_str());
        let debug: Named<OrderStatus> = Named::from_word(&format!("{status:?}"));
        assert!(!debug.is_known(), "the Debug spelling is no status any more: {status:?}");
    }
    assert!(!Named::<OrderStatus>::from_word("SIDEWAYS").is_known());
}

/// A tier, a position side and an interval read exactly: no case folding, no fold into a default.
#[test]
fn every_word_reads_exactly() {
    assert_eq!(Named::<AccountTier>::from_word("demo"), Named::Known(AccountTier::Demo));
    assert!(!Named::<AccountTier>::from_word("sim").is_known());
    use crate::events::PositionSide;
    assert_eq!(Named::<PositionSide>::from_word("SHORT"), Named::Known(PositionSide::Short));
    assert!(!Named::<PositionSide>::from_word("short").is_known(), "never folded into BOTH");
    let funding: Named<vike_marketdata::interval::BarInterval> = Named::from_word("funding");
    assert_eq!(funding.to_string(), "funding");
    assert!(!Named::<vike_marketdata::interval::BarInterval>::from_word("01m").is_known());
}

/// An event kind reads as its wire tag and only that (the tag of every `Event` row, `FillEvent` not `Fill`), and writes
/// back the bytes the strict `EventKind` serde wrote.
#[test]
fn an_event_kind_reads_as_its_wire_tag_and_writes_the_serde_bytes() {
    use crate::events::{Event, EventKind};
    for row in Event::TABLE {
        let kind: Named<EventKind> = Named::from_word(row.wire_tag);
        let known = kind.get().unwrap_or_else(|| panic!("{} reads", row.wire_tag));
        assert_eq!(known.wire_tag(), row.wire_tag);
        assert_eq!(serde_json::to_string(&kind).unwrap(), serde_json::to_string(&known).unwrap());
    }
    assert!(!Named::<EventKind>::from_word("Fill").is_known(), "the variant name is no tag");
    assert!(!Named::<EventKind>::from_word("OrderParked").is_known());
}
