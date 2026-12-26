//! The `VenueCatalog` verb family: one venue's PUBLIC instrument list, answered from the mounted
//! catalog lane and never from the store. `handle_request` (the parent module) routes the request
//! here and passes the lane and nothing else — no `store` handle, which is the point of the verb
//! (`docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md`'s decision 1). A `backtester`
//! is answered by [`held_venue_catalog_verb`]: what the lane and the kept lists already hold, never a fetch.

use super::*;

/// **Serve one venue's instrument list** — the [`Request::VenueCatalog`] handler.
///
/// ⚠ **It takes no `store` parameter, and that absence is the whole of
/// `docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md`'s decision 1.**
/// Its two neighbours — `backfill_verb` and `seed_series_verb` — both write the served store and
/// both read it back; this one cannot, because it is handed no handle. That is why 0058's four-part
/// rule is inapplicable here rather than satisfied, and why the additive/idempotent leg of it is
/// declared VACUOUS in that record rather than claimed: there is no durable shared state for the
/// leg to grip.
///
/// # ⚠ Almost every outcome is a SUCCESS, which is the opposite of this file's usual shape
///
/// An unarmed lane, a credentialed venue, an un-enumerable venue and a venue this build does not
/// serve are all `Response::VenueCatalog` values. Only two things are [`Response::Error`]: a
/// MALFORMED venue string, and a provider that failed mid-fetch. The reason is that "which venues
/// can I refresh" is a question the Data Manager asks every time it opens, and a stream of errors
/// is the wrong shape for a routine answer — while an EMPTY LIST would be the wrong shape for a
/// refusal, because for `ig` and `ibkr` an empty list is the truthful answer to a different
/// question (0062's decision 5).
///
/// # The gate order, and why each step is where it is
///
/// 1. **SHAPE** ([`validate_catalog_venue`]) — the one genuinely exceptional input, refused before
///    anything is consulted.
/// 2. **ARMING** — a success, and deliberately before the venue's nature: an unarmed server should
///    say so about EVERY venue rather than leaking which ones it would have served.
/// 3. **THE VENUE'S OWN NATURE** (`vike_catalog::catalog_availability`) — consulted BEFORE the
///    mounted table, so `ibkr` is told it has no bulk list rather than that this build lacks a
///    provider. Both are true; only the first is useful, and only the first stays true after a
///    rebuild.
/// 4. **THE TABLE** — a `PublicBulk` venue with no mounted provider is a BUILD fact, and the
///    refusal names what is served.
/// 5. **THE LANE'S BOUNDS** — last, because the bucket is the only check with a side effect a
///    refusal should not have paid for. The memo is consulted inside `admit`, before the bucket, so
///    a fresh answer spends no token.
pub(super) fn venue_catalog_verb(venue: &str, lane: Option<&CatalogLane>) -> Response {
    match catalog_outcome(venue, lane) {
        Ok(outcome) => Response::VenueCatalog(CatalogListing { venue: venue.to_string(), outcome }),
        Err(why) => Response::Error(why),
    }
}

/// **The five gates and the fetch, as an outcome** — [`venue_catalog_verb`]'s whole body, shared with the kept lists'
/// refresh (`crate::instrument_lists`), so a refresh is gated, bucketed and memoized EXACTLY as the Observe verb is.
/// `Ok` is every routine answer (a listing, `NotArmed`, a refusal); `Err` is the exceptional: a malformed venue, a
/// spent bucket, or a provider that failed mid-fetch.
pub(crate) fn catalog_outcome(
    venue: &str,
    lane: Option<&CatalogLane>,
) -> Result<CatalogOutcome, String> {
    // Gate 1.
    if let Err(why) = validate_catalog_venue(venue) {
        return Err(format!("catalog: {why}"));
    }
    let listed = Ok;
    let (lane, provider) = match routine_answer(venue, lane) {
        Ok(served) => served,
        Err(outcome) => return listed(outcome),
    };
    // Gate 5.
    let now = Instant::now();
    match lane.admit(venue, now) {
        // The reply owns its rows (the wire's `Vec`), copied here, outside the lane's lock.
        CatalogAdmission::Cached(instruments) => listed(CatalogOutcome::Listed {
            truncated: instruments.len() >= CATALOG_MAX_INSTRUMENTS,
            cached: true,
            instruments: instruments.to_vec(),
        }),
        CatalogAdmission::Refused(why) => Err(why),
        CatalogAdmission::Fetch => match provider() {
            Ok(instruments) => {
                // ⚠ The cap is applied by the provider seam (`crate::catalog`'s `list_via`), so a
                // full-length list IS a truncated one. Computing the flag from the length rather
                // than carrying it through the memo keeps the cached and fresh arms answering
                // identically, which is the property `cached` exists to make visible.
                let truncated = instruments.len() >= CATALOG_MAX_INSTRUMENTS;
                lane.remember(venue, instruments.as_slice().into(), now);
                listed(CatalogOutcome::Listed { instruments, truncated, cached: false })
            }
            // No account of a held-session venue holds a session: the gatewayhub asked nothing, so it
            // is a routine refusal (no error, and the kept list stays), memoized no more than a failure.
            Err(CatalogNotListed::NoSession(_)) => {
                listed(CatalogOutcome::Refused(CatalogRefusal::NeedsCredentials))
            }
            // ⚠ NOTHING is memoized on a failure — see `CatalogLane::remember`'s doc: caching a
            // blip would turn a venue being briefly down into six hours of refusal.
            Err(e) => Err(format!("catalog {venue}: {e}")),
        },
    }
}

/// **Gates 2 to 4**: the lane's arming, the venue's own nature and the table, each a routine answer that asks no
/// venue (`Err`, the outcome to answer). `Ok` is the lane and the provider gate 5 may ask.
fn routine_answer<'l>(
    venue: &str,
    lane: Option<&'l CatalogLane>,
) -> Result<(&'l CatalogLane, &'l crate::catalog::CatalogFn), CatalogOutcome> {
    // Gate 2 — see `venue_catalog_verb`'s doc: a SUCCESS, not a refusal, and deliberately so.
    let Some(lane) = lane else {
        return Err(CatalogOutcome::NotArmed);
    };
    let not_served = || {
        let supported = lane.table().supported().iter().map(|s| s.to_string()).collect();
        CatalogOutcome::Refused(CatalogRefusal::NotServed { supported })
    };
    // Gate 3.
    match catalog_availability(venue) {
        CatalogAvailability::Credentialed => {
            return Err(CatalogOutcome::Refused(CatalogRefusal::NeedsCredentials));
        }
        CatalogAvailability::NoBulkList { why } => {
            return Err(CatalogOutcome::Refused(CatalogRefusal::NoBulkList {
                why: why.to_string(),
            }));
        }
        // A well-formed slug that names no roster venue. Reported as NOT SERVED rather than as a
        // venue property, because this server genuinely cannot serve it and saying anything about
        // its catalog would be inventing a fact about a venue that does not exist.
        CatalogAvailability::UnknownVenue => return Err(not_served()),
        // A held-session venue (fxcm) goes on: whether a session is held is the gatewayhub's to say,
        // and its "none" comes back below as `NoSession`, the routine refusal.
        CatalogAvailability::PublicBulk | CatalogAvailability::HeldSession => {}
    }
    // Gate 4.
    let provider = lane.table().get(venue).ok_or_else(not_served)?;
    Ok((lane, provider))
}

/// **A `backtester`'s `VenueCatalog`** (the research cloud's row 9.3, the owner's «yes» of 2026-12-10): answered from
/// what this server already HOLDS and never from the venue, so a stranger's ask cannot spend the venue-API budget the
/// trading on this box needs. Gates 1 to 4 are [`venue_catalog_verb`]'s; gate 5 asks no provider and spends no bucket
/// token. It answers, in this order:
///
/// 1. the lane's memo while it is fresh (`crate::catalog::CatalogLane::held`);
/// 2. else the venue's KEPT list, with nothing the operator wrote by hand
///    (`crate::instrument_lists::venue_own_rows`);
/// 3. else `RefusalDatahub::CatalogNotHeld`.
///
/// **The refresh rule: only the operator's side moves either cache.** The memo is filled by an ask of any other role,
/// which fetches under gate 5's bucket and TTL (`CATALOG_TTL`, or the box's `config.datahub_catalog_ttl_secs` row);
/// the kept list by the operator's refresh (`Request::RefreshInstrumentLists`: `vike-trader data catalog refresh`, the
/// Data Manager's Refresh), never by a timer (decision 0062's amendment of 2026-11-16). A `backtester`'s ask fills and
/// refreshes neither, whatever their age, so its answer is `cached: true` and at most as old as the operator's last
/// refresh of the venue.
pub(super) fn held_venue_catalog_verb(
    venue: &str,
    lane: Option<&CatalogLane>,
    instruments: Option<&std::path::Path>,
) -> Response {
    // Gate 1 refuses a malformed venue there before anything is read, the shape a path is never built from.
    if validate_catalog_venue(venue).is_err() {
        return venue_catalog_verb(venue, lane);
    }
    let outcome = match routine_answer(venue, lane) {
        Err(outcome) => outcome,
        Ok((lane, _)) => {
            let kept = || {
                let list = crate::instrument_lists::parsed_kept_list(instruments?, venue)?;
                let mut own = crate::instrument_lists::venue_own_rows((*list).clone()).instruments;
                // The verb's frame bound, as the provider seam applies it to a fetch.
                own.truncate(CATALOG_MAX_INSTRUMENTS);
                Some(own)
            };
            let Some(instruments) =
                lane.held(venue, Instant::now()).map(|l| l.to_vec()).or_else(kept)
            else {
                let venue = venue.to_string();
                let refusal =
                    vike_datahub_client::refusals::RefusalDatahub::CatalogNotHeld { venue };
                return Response::Refused(refusal.into());
            };
            CatalogOutcome::Listed {
                truncated: instruments.len() >= CATALOG_MAX_INSTRUMENTS,
                cached: true,
                instruments,
            }
        }
    };
    Response::VenueCatalog(CatalogListing { venue: venue.to_string(), outcome })
}
