//! The account's currency on the balance path: a balance whose currency is only assumed, fxcm's balance gate, and the rate stamp's proof and belt.

use super::*;

/// A reconcile client that reports `cash` and counts how often the venue's balance was asked.
struct Cash {
    cash: f64,
    asked: AtomicUsize,
}

impl vike_execution::recon::ReconcileClient for Cash {
    fn fetch_order_status_reports(
        &self,
        _since: i64,
    ) -> Result<Vec<vike_model::OrderStatusReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<vike_model::FillReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_position_status_reports(
        &self,
    ) -> Result<Vec<vike_model::PositionStatusReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Ok(Some(self.cash))
    }
}

/// **The balance of an account whose currency is only ASSUMED is not handed to the node** (review MEDIUM-2: the
/// figure of oanda, ig and fxcm is the account's home-currency cash with no currency beside it, and the node
/// adopts it into a ledger labelled with the assumed USD): the pass is answered `None` ("not reported") without
/// asking the venue, from the first silent read until the venue states the currency, and only for these venues
/// (ctrader fences itself, ibkr's client withholds itself, dukascopy has no leg). Every other fetch is untouched.
#[test]
fn the_balance_of_an_account_whose_currency_is_only_assumed_is_not_handed_to_the_node() {
    use super::assumed_currency::{CURRENCY_SAID, source_currency, start_currency};
    use crate::trade::recon::fetch_for;
    use vike_gatewayhub_client::proto::{ReconcileKind, ReconcilePayload};
    use vike_model::AccountCurrency;

    let lane = facts_lane(&OANDA_REG);
    let target = |venue: &str, account: &str| account_key(&format!("{venue}#{account}"));
    for venue in ["oanda", "ig"] {
        // an account the venue STATED: its balance lands, and a later silent read does not take that away
        let client = Cash { cash: 12.5, asked: AtomicUsize::new(0) };
        let stated = target(venue, "BALSTATED");
        start_currency(
            &CURRENCY_SAID,
            venue,
            "BALSTATED",
            AccountCurrency::Stated(vike_model::Asset::USD),
        );
        assert_eq!(lane.balance_withheld(stated, AccountTier::Demo), None, "{venue}: stated");
        assert_eq!(
            fetch_for(&client, ReconcileKind::Balance, &lane, stated, AccountTier::Demo),
            Ok(ReconcilePayload::Balance(Some(12.5))),
            "{venue}: a stated currency's balance lands"
        );
        start_currency(
            &CURRENCY_SAID,
            venue,
            "BALSTATED",
            AccountCurrency::Assumed { why: "no row".into() },
        );
        source_currency(&CURRENCY_SAID, venue, "BALSTATED", Err("timed out".into()));
        assert_eq!(
            lane.balance_withheld(stated, AccountTier::Demo),
            None,
            "{venue}: never downgraded to assumed"
        );

        // an account whose START read nothing: assumed, and its balance is not handed to the node
        let t = target(venue, "BALASSUMED");
        start_currency(
            &CURRENCY_SAID,
            venue,
            "BALASSUMED",
            AccountCurrency::Assumed { why: "no row".into() },
        );
        let why = lane.balance_withheld(t, AccountTier::Demo).expect("assumed: withheld");
        assert!(why.contains("only ASSUMED") && why.contains(venue), "{venue}: {why}");
        assert_eq!(
            fetch_for(&client, ReconcileKind::Balance, &lane, t, AccountTier::Demo),
            Ok(ReconcilePayload::Balance(None)),
            "{venue}: not reported"
        );
        assert_eq!(
            client.asked.load(Ordering::SeqCst),
            1,
            "{venue}: the venue was not asked again"
        );
        assert!(
            matches!(
                fetch_for(&client, ReconcileKind::Positions, &lane, t, AccountTier::Demo),
                Ok(ReconcilePayload::Positions(p)) if p.is_empty()
            ),
            "{venue}: every other fetch is untouched"
        );
        // a RATE SOURCE that now reads the currency (EUR) does not lift it: the engine is still the start's USD
        source_currency(
            &CURRENCY_SAID,
            venue,
            "BALASSUMED",
            Ok(vike_model::Asset::from_word("EUR").expect("EUR")),
        );
        assert!(
            lane.balance_withheld(t, AccountTier::Demo).is_some(),
            "{venue}: only a start moves it"
        );
        // ...the next start, which reads the venue, does
        start_currency(
            &CURRENCY_SAID,
            venue,
            "BALASSUMED",
            AccountCurrency::Stated(vike_model::Asset::from_word("EUR").unwrap()),
        );
        assert_eq!(lane.balance_withheld(t, AccountTier::Demo), None, "{venue}: stated by a start");
    }
    // the venues that fence themselves are never withheld by the lane, whatever was said about them
    for venue in ["ctrader", "ibkr", "dukascopy", "bybit"] {
        start_currency(
            &CURRENCY_SAID,
            venue,
            "BALASSUMED",
            AccountCurrency::Assumed { why: "no row".into() },
        );
        assert_eq!(
            lane.balance_withheld(target(venue, "BALASSUMED"), AccountTier::Demo),
            None,
            "{venue}"
        );
    }
}

/// A FXCM session that states `BASE_CRNCY` `code`, behind the real registry (`vike_fxcm::account::reads`).
struct StatesCurrency(&'static str);

impl vike_fxcm::account::reads::SessionReads for StatesCurrency {
    fn system_properties(&self) -> vike_fxcm::account::quote_rate::PropertiesRead {
        vike_fxcm::account::quote_rate::PropertiesRead::Json(
            serde_json::json!({ "BASE_CRNCY": self.0 }).to_string(),
        )
    }
    fn offers(&self) -> Result<String, String> {
        Err("no offers in this fixture".to_string())
    }
}

/// **FXCM's balance gate reads what the START told the node, never what the session says now** (review 2, HIGH-1):
/// the account was started with no session behind it (the ruling's USD, ASSUMED), and a session that states EUR
/// registers afterwards, so `currency_is_assumed` (the session's own decision) says "stated" while the engine is
/// still the start's assumed USD, and the EUR cash would be adopted as dollars. The balance stays withheld until a
/// START reads the currency, and that start is told EUR, unflagged, whatever the engine is mounted on (HIGH-2).
#[test]
fn fxcms_balance_gate_reads_what_the_start_told_not_what_the_session_says_now() {
    let lane = facts_lane(&OANDA_REG);
    let t = account_key("fxcm#FXTOLD");
    let ask = AdapterStart { symbol: "EURUSD".to_string(), ..start() };
    assert_eq!(
        account_currency_wire(lane.account_currency_stated(t, AccountTier::Demo, &ask).as_ref()),
        (Some(vike_model::Asset::USD), true)
    );
    assert!(
        lane.balance_withheld(t, AccountTier::Demo).is_some(),
        "assumed at the start: withheld"
    );

    let entry =
        vike_fxcm::account::reads::register("FXTOLD", std::sync::Arc::new(StatesCurrency("EUR")));
    assert!(
        lane.balance_withheld(t, AccountTier::Demo).is_some(),
        "the session states EUR now, but the engine the start anchored is still the assumed USD"
    );

    assert_eq!(
        account_currency_wire(lane.account_currency_stated(t, AccountTier::Demo, &ask).as_ref()),
        (vike_model::Asset::from_word("EUR"), false),
        "a start that reads the venue is told what it states, whatever the mount is quoted in"
    );
    assert_eq!(
        lane.balance_withheld(t, AccountTier::Demo),
        None,
        "the next engine is EUR, and its balance lands"
    );
    vike_fxcm::account::reads::unregister("FXTOLD", &entry);
}

/// **A rate stamp carries the PROOF that the venue named the currency it states** (A52 (b),
/// `SymbolPropertiesWire::account_currency_stated`): the stamp reads `USD` for an assumed USD exactly as for a stated one, so
/// the proof is the memory of what the venue itself said (oanda, ctrader), true for THAT currency only. An answer
/// with no ledger stamp, an assumption, a failed read and a venue whose rates state no ledger prove nothing.
#[test]
fn a_rate_stamp_carries_the_proof_that_the_venue_named_the_currency() {
    use super::assumed_currency::{CURRENCY_SAID, source_currency, start_currency};
    use vike_model::AccountCurrency;
    let lane = facts_lane(&OANDA_REG);
    let on = |venue: &str, account: &str| account_key(&format!("{venue}#{account}"));
    let stamped = |currency: &str| SymbolPropertiesWire {
        account_currency: vike_model::Asset::from_word(currency),
        ..SymbolPropertiesWire::default()
    };
    for venue in ["oanda", "ctrader"] {
        let t = on(venue, "STAMPPROOF");
        let proven = |currency: &str| {
            lane.stamp_stated(t, AccountTier::Demo, stamped(currency)).account_currency_stated
        };
        assert!(!proven("USD"), "{venue}: nothing said yet");
        start_currency(
            &CURRENCY_SAID,
            venue,
            "STAMPPROOF",
            AccountCurrency::Assumed { why: "no row".into() },
        );
        source_currency(&CURRENCY_SAID, venue, "STAMPPROOF", Err("timed out".into()));
        assert!(!proven("USD"), "{venue}: an assumed USD stamps USD and proves nothing");
        source_currency(&CURRENCY_SAID, venue, "STAMPPROOF", Ok(vike_model::Asset::USD));
        assert!(proven("USD"), "{venue}: the venue named USD");
        assert!(!proven("EUR"), "{venue}: ...and did not name EUR");
        assert!(
            !lane
                .stamp_stated(t, AccountTier::Demo, SymbolPropertiesWire::default())
                .account_currency_stated,
            "{venue}: an answer that states no ledger proves nothing"
        );
    }
    // a venue whose rates state no ledger of their own is never proven, whatever the memory holds
    for venue in ["ibkr", "ig", "dukascopy", "bybit"] {
        source_currency(&CURRENCY_SAID, venue, "STAMPPROOF", Ok(vike_model::Asset::USD));
        assert!(
            !lane
                .stamp_stated(on(venue, "STAMPPROOF"), AccountTier::Demo, stamped("USD"))
                .account_currency_stated,
            "{venue}"
        );
    }
}

/// **The belt lets go together with the node's lift, for the assumed currency only** (A52 (b)): an oanda or ig
/// account whose start assumed USD is withheld until a rate source reads the venue's word; EUR keeps it withheld
/// (EUR cash under a USD label), USD ends it (the label was right).
#[test]
fn the_belt_lets_go_when_the_venue_states_the_very_usd_the_start_assumed() {
    use super::assumed_currency::{CURRENCY_SAID, source_currency, start_currency};
    use vike_model::AccountCurrency;
    let lane = facts_lane(&OANDA_REG);
    for venue in ["oanda", "ig"] {
        let t = account_key(&format!("{venue}#BELTLIFT"));
        start_currency(
            &CURRENCY_SAID,
            venue,
            "BELTLIFT",
            AccountCurrency::Assumed { why: "no row".into() },
        );
        assert!(
            lane.balance_withheld(t, AccountTier::Demo).is_some(),
            "{venue}: assumed at the start"
        );
        source_currency(
            &CURRENCY_SAID,
            venue,
            "BELTLIFT",
            Ok(vike_model::Asset::from_word("EUR").expect("EUR")),
        );
        assert!(
            lane.balance_withheld(t, AccountTier::Demo).is_some(),
            "{venue}: EUR is not what the label says"
        );
        source_currency(&CURRENCY_SAID, venue, "BELTLIFT", Ok(vike_model::Asset::USD));
        assert_eq!(
            lane.balance_withheld(t, AccountTier::Demo),
            None,
            "{venue}: the venue confirmed the label"
        );
    }
}

/// **FXCM's stamp is proven by its session's own word, and its belt follows a session that now STATES the USD the
/// start assumed** (A52 (b)): the account was started with no session (the ruling's USD, ASSUMED, withheld), and a
/// session that states USD registers afterwards: the stamp is proven for USD only, and the belt lets go with
/// the node's lift. A session that assumed its own USD proves nothing and keeps the belt.
#[test]
fn fxcms_stamp_is_proven_by_the_sessions_own_word_and_its_belt_follows() {
    let lane = facts_lane(&OANDA_REG);
    let t = account_key("fxcm#FXPROOF");
    let stamped = |currency: &str| SymbolPropertiesWire {
        account_currency: vike_model::Asset::from_word(currency),
        ..SymbolPropertiesWire::default()
    };
    assert!(
        !lane.stamp_stated(t, AccountTier::Demo, stamped("USD")).account_currency_stated,
        "no session: nothing was stated"
    );
    let ask = AdapterStart { symbol: "EURUSD".to_string(), ..start() };
    assert_eq!(
        account_currency_wire(lane.account_currency_stated(t, AccountTier::Demo, &ask).as_ref()),
        (Some(vike_model::Asset::USD), true)
    );
    assert!(
        lane.balance_withheld(t, AccountTier::Demo).is_some(),
        "assumed at the start: withheld"
    );

    let entry =
        vike_fxcm::account::reads::register("FXPROOF", std::sync::Arc::new(StatesCurrency("USD")));
    assert!(
        lane.stamp_stated(t, AccountTier::Demo, stamped("USD")).account_currency_stated,
        "the session named USD"
    );
    assert!(
        !lane.stamp_stated(t, AccountTier::Demo, stamped("EUR")).account_currency_stated,
        "...and not EUR"
    );
    assert_eq!(
        lane.balance_withheld(t, AccountTier::Demo),
        None,
        "the session confirms the label the start assumed"
    );
    vike_fxcm::account::reads::unregister("FXPROOF", &entry);
}
