//! The `[exchange.resolution]` table at the harness's edge: the table is `vike_model::ProfileExchangeResolution`
//! (decision 0327), and this module checks its shape ([`validate_resolution_shape`]) and builds the binary-outcome
//! settlement source the engine consumes ([`resolution_build`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::parse_timestamp;
use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;
use vike_model::ProfileExchangeResolution;
use vike_simulator::ResolutionSource;
use vike_strategy::TokenId;

#[cfg(doc)]
use super::ProfileBacktest;

/// Structural checks of `resolution` that need no I/O — run at profile-parse time by
/// [`ProfileBacktest::validate`]. The winners-file read and the coverage check live in
/// [`resolution_build`], which is the first point that knows the profile's `base_dir`.
pub(super) fn validate_resolution_shape(
    resolution: &ProfileExchangeResolution,
) -> Result<(), HarnessError> {
    if resolution.kind != "binary_outcome" {
        return Err(HarnessError::from(RefusalBacktestProfile::ExchangeResolutionKindUnknown {
            kind: resolution.kind.clone(),
        }));
    }
    if resolution.window_ms <= 0 {
        return Err(HarnessError::from(
            RefusalBacktestProfile::ExchangeResolutionWindowNotPositive {
                window_ms: resolution.window_ms,
            },
        ));
    }
    for (slug, wi) in &resolution.winners {
        if !(0..=1).contains(wi) {
            return Err(HarnessError::from(
                RefusalBacktestProfile::ExchangeResolutionWinnerNotBinary {
                    slug: slug.clone(),
                    wi: *wi,
                },
            ));
        }
    }
    if let Some(s) = &resolution.end_timestamp {
        parse_timestamp(s)?;
    }
    Ok(())
}

/// Build `resolution`'s settlement source + its `resolution_end_timestamp` for a run over `symbols`.
///
/// `base_dir` resolves a relative [`ProfileExchangeResolution::path`]. Fails when a series symbol parses as a
/// window token whose slug has no binary winner (see the type doc for why that is an error
/// and not a shrug).
pub fn resolution_build(
    resolution: &ProfileExchangeResolution,
    base_dir: Option<&Path>,
    symbols: &[String],
) -> Result<(ResolutionSource, Option<i64>), HarnessError> {
    validate_resolution_shape(resolution)?;
    let mut winners: BTreeMap<String, u8> = BTreeMap::new();
    if let Some(path) = resolution.winners_file(base_dir) {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| HarnessError::Io(format!("{}: {e}", path.display())))?;
        let mut dropped = 0usize;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((slug, wi)) = line.split_once(',') else { continue };
            // ClickHouse `FORMAT CSVWithNames` quotes the slug; a quoted key matches NO
            // token symbol, so unquoting is load-bearing, not cosmetic.
            let slug = slug.trim().trim_matches('"');
            let Ok(wi) = wi.trim().parse::<i64>() else {
                continue; // the CSVWithNames header row lands here
            };
            match wi {
                0 | 1 => {
                    winners.insert(slug.to_string(), wi as u8);
                }
                // NOT coerced — a market that resolved to something a two-outcome payout
                // cannot represent, or an unresolved (-1) row. Dropped here; the coverage
                // check below turns it into a hard error if the run actually needs it.
                _ => dropped += 1,
            }
        }
        if dropped > 0 {
            tracing::warn!(
                path = %path.display(),
                dropped,
                "exchange.resolution: dropped rows with a non-binary winning_index"
            );
        }
    }
    for (slug, wi) in &resolution.winners {
        winners.insert(slug.clone(), *wi as u8);
    }

    // Coverage: every tradeable window token in the run must have a payout, else its
    // position would silently end the run marked at the last traded price.
    let window_ms = resolution.window_ms;
    let mut latest_sts: Option<i64> = None;
    let mut missing: BTreeSet<String> = BTreeSet::new();
    for symbol in symbols {
        let Some(token) = TokenId::parse(symbol) else { continue };
        let slug = symbol.rsplit_once('#').map(|(s, _)| s).unwrap_or(symbol);
        if !winners.contains_key(slug) {
            missing.insert(slug.to_string());
        }
        latest_sts = Some(latest_sts.map_or(token.sts, |m: i64| m.max(token.sts)));
    }
    if !missing.is_empty() {
        let names: Vec<&str> = missing.iter().take(5).map(String::as_str).collect();
        return Err(HarnessError::from(
            RefusalBacktestProfile::ExchangeResolutionWindowsWithoutWinner {
                missing: missing.len(),
                names: names.iter().map(|name| name.to_string()).collect(),
            },
        ));
    }

    let end_ts = match &resolution.end_timestamp {
        Some(s) => Some(parse_timestamp(s)?),
        None => latest_sts.map(|sts| sts * 1000 + window_ms),
    };

    let source: ResolutionSource = Box::new(move |symbol: &str, ts: i64| {
        let token = TokenId::parse(symbol)?;
        let slug = symbol.rsplit_once('#').map(|(s, _)| s)?;
        let wi = *winners.get(slug)?;
        if ts < token.sts * 1000 + window_ms {
            return None; // still trading
        }
        Some(if token.oidx == wi { 1.0 } else { 0.0 })
    });
    Ok((source, end_ts))
}
