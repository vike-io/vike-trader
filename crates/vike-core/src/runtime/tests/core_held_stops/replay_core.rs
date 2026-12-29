//! **Suspect 3: the entry holds on a REPLAY core** (`core_held.rs`'s `hold_entry_arms`, which no `replay_core` test
//! gates). The hold is put on where an account's first-pass wait begins (`note_trading_status_fact`'s
//! `FirstBalancePending`), and a replay core never meets that fact: the fact is never journaled (`CoreThread::dispatch`'s
//! `journaled`), the refold skips one, and the replay core's `CoreConfig::first_pass_owed` is empty. Were it met, a hold
//! there would be inert all the same: it keeps back only a PRICE's fire, a replay core reads no price, and a live fire is
//! re-applied from its own journaled record. So no replay can diverge by a hold; what can break is the fence that keeps
//! the fact out of every journal, which the test below pins.

use super::*;
use vike_order_sessions::OrderSessions;

/// THE FENCE. A live journaled core is told its account owes its first pass (the fact through the dispatcher, as the
/// host sends it) and holds its restored opening arm for it; its journal gains no record by it, so no replay can meet
/// the fact. On IG.
#[test]
fn the_fact_an_entry_hold_starts_at_is_never_journaled() {
    const IG: Venue = Venue::Ig;
    let dir = crate::scratch::Scratch::reserved("core-held-entry-fact");
    let mut arm = plain_arm("e0", 1, 2.0, 105.0);
    arm.terms.venue = IG;
    let config = CoreConfig {
        order_emulation_arms: vec![arm],
        conditionals_on_ticks: true,
        journal: Some(crate::runtime::JournalConfig::at(dir.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    let mut c = core_of(
        engine_on(IG, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    assert!(c.stop_hold("e0").is_none(), "PREMISE: no wait, no hold");
    let records = |c: &mut Core| {
        crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
            .expect("flush");
        let read =
            vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table());
        read.expect("readable").len()
    };
    c.write_snap(1);
    let before = records(&mut c);

    let route_key = vike_execution::testing::account_key(IG.word());
    let fact = vike_execution::TradingStatusFact::FirstBalancePending { route_key };
    c.dispatch(Ingest::TradingStatusFact(fact));
    assert!(c.stop_hold("e0").is_some(), "PREMISE: the fact holds the entry");
    assert_eq!(records(&mut c), before, "the fact left no record a replay could meet");
}
