use super::*;
use crate::catalog::gamma::GammaMarket;

#[test]
fn a_family_names_its_window_slugs() {
    let spec = window_spec_for("btc-updown-5m").unwrap();
    assert_eq!(spec.bucket_ms, 300_000);
    // 1970-01-01T00:07:30Z floors to the 00:05 window ⇒ unix 300.
    assert_eq!(spec.window_slugs(450_000)[0], "btc-updown-5m-300");
}

/// The family key must be exactly what the venue calls the series, so a customer can verify it
/// by pasting the rendered slug into polymarket.com. This pins that `btc-updown-5m` produces
/// byte-identical slugs to the venue's own `WindowSpec::updown("btc", 300_000)` helper.
#[test]
fn the_family_key_agrees_with_the_venues_own_updown_spec() {
    let ours = window_spec_for("btc-updown-5m").unwrap();
    let theirs = WindowSpec::updown("btc", 300_000);
    assert_eq!(ours.slug_template, theirs.slug_template);
    assert_eq!(ours.bucket_ms, theirs.bucket_ms);
    assert_eq!(ours.window_slugs(1_700_000_000_000), theirs.window_slugs(1_700_000_000_000));
}

/// An hourly series is spelled `60m` by Gamma, not `1h`. Accepting `1h` here would build slugs
/// that resolve to nothing and record silence. The grammar itself is pinned beside its home,
/// `crates/vike-catalog/src/family.rs`'s `only_the_minute_spelling_is_accepted`; this pins that
/// `window_spec_for` runs it and returns its refusal text unchanged.
#[test]
fn only_the_minute_spelling_is_accepted() {
    assert_eq!(window_spec_for("eth-updown-60m").unwrap().bucket_ms, 3_600_000);
    for refused in ["eth-updown-1h", "btc-updown-0m", "some-event-slug"] {
        assert_eq!(
            window_spec_for(refused).unwrap_err(),
            vike_catalog::polymarket_family_minutes(refused).unwrap_err(),
            "{refused}: the bridge returns the catalog's refusal text"
        );
    }
    assert!(window_spec_for("eth-updown-1h").unwrap_err().contains("`-5m`"));
}

struct FixtureGamma(Vec<GammaMarket>);

impl GammaSource for FixtureGamma {
    fn list(
        &self,
        _a: bool,
        _l: usize,
        _c: &str,
    ) -> Result<(Vec<GammaMarket>, Option<String>), String> {
        Ok((self.0.clone(), None))
    }
    fn by_slug(&self, slug: &str, _s: FetchSpec) -> Result<Option<GammaMarket>, String> {
        Ok(self.0.iter().find(|m| m.slug == slug).cloned())
    }
}

struct FailingGamma;

impl GammaSource for FailingGamma {
    fn list(
        &self,
        _a: bool,
        _l: usize,
        _c: &str,
    ) -> Result<(Vec<GammaMarket>, Option<String>), String> {
        Err("gamma: connection reset".into())
    }
    fn by_slug(&self, _slug: &str, _s: FetchSpec) -> Result<Option<GammaMarket>, String> {
        Err("gamma: connection reset".into())
    }
}

fn market(slug: &str, tokens: &[&str]) -> GammaMarket {
    GammaMarket {
        slug: slug.into(),
        condition_id: format!("0x{slug}"),
        active: true,
        tick_size: 0.01,
        outcomes: vec!["Up".into(), "Down".into()],
        // decimal token ids: `1x` the first window's, `2x` the second's (`x1` Down, `x2` Up)
        token_ids: tokens
            .iter()
            .map(|s| vike_model::PolymarketTokenId::from_word(s).unwrap())
            .collect(),
        ..Default::default()
    }
}

fn family(gamma: Box<dyn GammaSource + Send>) -> RollingFamily {
    RollingFamily::with_source("btc-updown-5m", gamma, FetchSpec::default()).unwrap()
}

/// The current window plus the look-ahead one — a recorder must already be streaming the next
/// window's book when the current one expires, or every rotation starts with a hole.
#[test]
fn the_desired_set_is_the_current_plus_next_windows_tokens() {
    let mut f = family(Box::new(FixtureGamma(vec![
        market("btc-updown-5m-300", &["12", "11"]),
        market("btc-updown-5m-600", &["22", "21"]),
    ])));

    let got = f.desired(450_000).unwrap();

    assert_eq!(got, ["11", "12", "21", "22"].iter().map(|s| s.to_string()).collect());
}

/// A future window Gamma has not listed yet is NORMAL — it is simply absent and retried, not an
/// error that would freeze the whole subscription.
#[test]
fn an_unlisted_future_window_is_not_an_error() {
    let mut f = family(Box::new(FixtureGamma(vec![market("btc-updown-5m-300", &["12"])])));

    let got = f.desired(450_000).unwrap();

    assert_eq!(got, ["12"].iter().map(|s| s.to_string()).collect());
}

/// A Gamma outage must surface as `Err` — the runtime reads that as UNKNOWN and changes nothing.
/// Returning an empty set here would unsubscribe every live book mid-outage.
#[test]
fn a_gamma_outage_is_an_error_not_an_empty_set() {
    let mut f = family(Box::new(FailingGamma));
    assert!(f.desired(450_000).is_err());
}

/// **The lane's spec**: its venue is polymarket, its offline admission is the catalog's grammar check
/// with the catalog's words, and a family's resolver is the one its factory builds.
#[test]
fn the_family_spec_admits_by_the_catalogs_grammar_and_resolves_through_its_factory() {
    use vike_bridge_core::family::FamilySpec;

    let spec = FamilySpecPolymarket::with_factory(Box::new(|family: &str| {
        let gamma = FixtureGamma(vec![market("btc-updown-5m-300", &["12", "11"])]);
        Ok(Box::new(RollingFamily::with_source(family, Box::new(gamma), FetchSpec::default())?)
            as Box<dyn SymbolResolver>)
    }));
    assert_eq!(spec.venue(), vike_model::Venue::Polymarket);
    assert_eq!(spec.admit("btc-updown-5m"), Ok(()));
    for refused in ["eth-updown-1h", "btc-updown-0m", "some-event-slug", ""] {
        assert_eq!(
            spec.admit(refused).unwrap_err(),
            vike_catalog::polymarket_family_minutes(refused).unwrap_err(),
            "{refused}: the spec refuses in the catalog's words"
        );
    }
    let mut resolver = spec.resolver("btc-updown-5m").expect("a resolver");
    assert_eq!(resolver.group(), Some("btc-updown-5m"));
    assert_eq!(
        resolver.desired(450_000).expect("resolved"),
        ["11", "12"].iter().map(|s| s.to_string()).collect()
    );
}
