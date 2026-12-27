//! An admitted contract the venue no longer lists is given back when nothing is held in it.

use super::*;

/// A restored engine that admitted `ETHUSDT` and holds nothing in it: the shape of a contract that expired.
fn restored_flat() -> vike_execution::EngineSnapshot {
    let mut snap = restored();
    snap.registry.clear();
    snap.account.positions.clear();
    snap
}

/// The facts of a venue whose list has no such instrument any more.
struct Gone;

impl SymbolAdmitter for Gone {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue.word();
        Err(SymbolPropertiesRequestError::Daemon(SymbolPropertiesRefusal {
            code: SymbolPropertiesRefusalCode::NoInstrument,
            reason: format!(
                "{venue}: no instrument {symbol} in the venue's instrument list (linear)"
            ),
            refusal_id: None,
        }))
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(100.0))
    }
}

impl AccountReadiness for Gone {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

fn released(sent: &[Command]) -> Vec<(String, String)> {
    sent.iter()
        .filter_map(|c| match c {
            Command::AdmitSymbol(a) if a.release => Some((a.route_key.word(), a.symbol.clone())),
            _ => None,
        })
        .collect()
}

/// **An admitted contract the venue no longer lists, with nothing held in it, is given back and asked for no
/// more**: not a miss, no retry, and it holds no slot. ⚠ KILL PROOF: drop the `give_back` arm of `readmit` and the
/// symbol comes back as a miss.
#[test]
fn a_flat_symbol_the_venue_no_longer_lists_is_given_back_at_the_boot() {
    let wanted = targets(&[restored_flat()]);
    assert_eq!(wanted.len(), 1, "{wanted:?}");
    assert!(wanted[0].flat, "nothing is held in it: {wanted:?}");
    let mut sent = Vec::new();
    let (done, missed) =
        readmit_and_price(&wanted, &Gone, &ReadmitPace::default(), |c| sent.push(c));
    assert!(missed.is_empty(), "{missed:?}");
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert_eq!(done.sent, 0);
    assert_eq!(released(&sent), vec![("bybit".to_string(), "ETHUSDT".to_string())]);
}

/// The same answer on a symbol the engine still holds something in is NOT given back: a live order or a position
/// in a contract that is gone is what an operator must see, so it stays the loud miss it was.
#[test]
fn a_symbol_with_a_live_order_stays_a_miss_when_the_venue_no_longer_lists_it() {
    let wanted = targets(&[restored()]);
    assert!(!wanted[0].flat, "the fixture holds a live order: {wanted:?}");
    let mut sent = Vec::new();
    let (done, missed) =
        readmit_and_price(&wanted, &Gone, &ReadmitPace::default(), |c| sent.push(c));
    assert_eq!(missed.len(), 1, "{:?}", done.failed);
    assert!(released(&sent).is_empty(), "a live order keeps the symbol");
}

/// A contract can go between the boot and a retry (a transient miss first, then the venue's answer): the retry
/// gives it back too and stops asking. ⚠ KILL PROOF: drop the arm in `round` and the symbol stays in `left`.
#[test]
fn a_retry_gives_back_a_flat_symbol_that_has_gone_since_the_boot() {
    let target = ReadmitTarget { flat: true, ..target("bybit", "ETHUSDT") };
    let missed = [ReadmitMiss { target, told: false, generation: 0 }];
    let mut sent = Vec::new();
    let left = retry_round(&missed, &Gone, |c| sent.push(c));
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(released(&sent), vec![("bybit".to_string(), "ETHUSDT".to_string())]);
}
