//! a PAPER account's OTHER symbols wait for its venue's market open, on every venue the model gives a clock (the
//! owner, 2026-11-21)

use super::*;
use crate::venue_backend::gateway::trade_lease_registry::PAPER_UNITS_OPEN_GRACE;

/// Saturday noon's FX open: Sunday 2026-11-15 21:00 UTC.
const SUNDAY_OPEN: i64 = SATURDAY_NOON + 33 * 3_600_000;

/// What the journal restores of a `tier` account of `venue` mounted on EURUSD that ADMITTED GBPUSD: the REAL
/// `snapshot_state`, with only its tier stated.
fn restored_at(venue: Venue, tier: AccountTier) -> vike_execution::EngineSnapshot {
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<vike_order_sessions::OrderSessions>::default(),
        venue,
        "EURUSD",
    );
    engine.admit_symbol(&admission(vike_execution::testing::account_key(venue.word()), "GBPUSD"));
    let mut snap = engine.snapshot_state();
    snap.tier = Some(tier);
    snap
}

/// The `account` table the boot reads NOW: one active row of `venue`'s default account at `tier`.
fn rows_at(venue: Venue, tier: AccountTier) -> AccountDirectory {
    let row = vike_secrets::account_row(1, venue.word(), tier, None, true);
    AccountDirectory::from_rows(vike_secrets::AccountRows::Known(vec![row]), None)
}

/// The target [`targets`] reads off [`restored_at`]'s paper ig account: GBPUSD, admitted and flat.
fn gbpusd() -> ReadmitTarget {
    ReadmitTarget { flat: true, ..target("ig", "GBPUSD") }
}

/// The source a weekend boot meets for a paper ig account: no ig demo login runs before the open, so every facts look
/// and price ask fails; each is recorded.
#[derive(Default)]
struct BeforeTheOpen {
    asked: std::sync::Mutex<Vec<String>>,
}

impl SymbolAdmitter for BeforeTheOpen {
    fn admission(
        &self,
        route_key: AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        self.asked.lock().unwrap().push(symbol.to_string());
        Err(SymbolPropertiesRequestError::Unavailable(format!(
            "no {} demo login is running",
            route_key.venue
        )))
    }

    fn price(&self, _: AccountRef, symbol: &str, _: bool) -> Result<Option<f64>, String> {
        self.asked.lock().unwrap().push(symbol.to_string());
        Err("no demo login is running".into())
    }
}

impl AccountReadiness for BeforeTheOpen {
    fn generation(&self, _: AccountRef) -> u64 {
        0
    }
}

/// **A paper account's OTHER admitted symbol waits for its market's open at a weekend boot, and is asked then** (the
/// owner, 2026-11-21: a paper account lives by its venue's clock, for every symbol it holds). A paper ig account
/// mounted on EURUSD that admitted GBPUSD, booted on a Saturday: the boot's pass asks nothing for GBPUSD and says no
/// ERROR (it said one per symbol: the venue's login is down until the open), one INFO names the open, and the symbol's
/// retry waits to the open plus the demo login's grace, whose first round then asks its facts and its price.
#[test]
fn a_paper_accounts_other_symbol_waits_for_the_open_at_a_weekend_boot_and_is_asked_then() {
    let engines = [restored_at(Venue::Ig, AccountTier::Paper)];
    let rows = rows_at(Venue::Ig, AccountTier::Paper);
    let before = BeforeTheOpen::default();
    let ((now, at_open), events) = vike_log::capture::captured(|| {
        let (now, at_open) = targets_at_open(&rows, targets(&engines), SATURDAY_NOON);
        let (_, missed) = readmit_and_price(&now, &before, &ReadmitPace::default(), |_| {});
        if !missed.is_empty() {
            say_missed(&missed);
        }
        (now, at_open)
    });
    assert!(before.asked.lock().unwrap().is_empty(), "nothing is asked before the open");
    assert!(at(&events, Level::ERROR).is_empty(), "{events:?}");
    assert!(now.is_empty(), "{now:?}");
    assert_eq!(at_open, vec![(SUNDAY_OPEN, vec![gbpusd()])]);
    assert!(
        at(&events, Level::INFO)
            .iter()
            .any(|e| e.message.contains("GBPUSD") && e.message.contains("2026-11-15T21:00:00Z")),
        "said once, with the open: {events:?}"
    );

    let asked = Asked::default();
    let mut waited = Vec::new();
    let misses = at_open[0]
        .1
        .iter()
        .map(|t| ReadmitMiss { target: t.clone(), told: false, generation: 0 })
        .collect();
    let left = retry_missed(
        misses,
        &open_retry_pauses(SUNDAY_OPEN, SATURDAY_NOON),
        far(),
        |pause| {
            waited.push(pause);
            true
        },
        |round| Some(retry_round(round, &asked, |_| {})),
    );
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(waited, [Duration::from_secs(33 * 3_600) + PAPER_UNITS_OPEN_GRACE], "to the open");
    let ig_gbpusd = vec![("ig".to_string(), "GBPUSD".to_string())];
    assert_eq!(*asked.looked.lock().unwrap(), ig_gbpusd, "asked at the open");
    assert_eq!(*asked.priced.lock().unwrap(), ig_gbpusd, "priced at the open");
}

/// **Only a paper account whose market is closed holds its symbols back**: the same paper ig account's symbol is asked
/// at a Wednesday boot, and on the Saturday a DEMO ig account's (its venue answers for itself) and a paper bybit
/// account's (bybit's book never closes) are asked at once.
#[test]
fn only_a_paper_account_whose_market_is_closed_holds_its_symbols_back() {
    let paper_ig = [restored_at(Venue::Ig, AccountTier::Paper)];
    assert_eq!(
        targets_at_open(
            &rows_at(Venue::Ig, AccountTier::Paper),
            targets(&paper_ig),
            WEDNESDAY_NOON
        ),
        (vec![gbpusd()], vec![])
    );
    for (venue, tier) in [(Venue::Ig, AccountTier::Demo), (Venue::Bybit, AccountTier::Paper)] {
        let engines = [restored_at(venue, tier)];
        let wanted = targets(&engines);
        assert_eq!(wanted.len(), 1, "{wanted:?}");
        assert_eq!(
            targets_at_open(&rows_at(venue, tier), wanted.clone(), SATURDAY_NOON),
            (wanted, vec![])
        );
    }
}

/// **The boot judges an account by the tier its row states NOW, not the one its journal recorded** (as the door, the
/// lane keeper and the unit stater do). An ig account moved from demo to paper while the node was down is held back
/// to the open at a weekend boot (its demo login is down: asking now said one ERROR per symbol), and one moved from
/// paper to demo is asked at once (its venue answers for itself).
#[test]
fn a_weekend_boot_holds_back_by_the_accounts_current_tier_not_its_journaled_one() {
    let was_demo = [restored_at(Venue::Ig, AccountTier::Demo)];
    assert_eq!(
        targets_at_open(&rows_at(Venue::Ig, AccountTier::Paper), targets(&was_demo), SATURDAY_NOON),
        (vec![], vec![(SUNDAY_OPEN, vec![gbpusd()])]),
        "demo in the journal, paper in the table: held back"
    );
    let was_paper = [restored_at(Venue::Ig, AccountTier::Paper)];
    assert_eq!(
        targets_at_open(&rows_at(Venue::Ig, AccountTier::Demo), targets(&was_paper), SATURDAY_NOON),
        (vec![gbpusd()], vec![]),
        "paper in the journal, demo in the table: asked now"
    );
}
