//! `data history fetch` — the arm of the per-subcommand `match` in `super` that holds its
//! grammar.
//!
//! Moved here verbatim from that function (code-layout phase 2, task 11). `resolve` keeps every
//! refusal the verbs share (the flags are read by `clap`, into one set shared by every verb), and
//! calls this once the verb is known; each parameter below is a local `resolve` holds under the
//! same name, so the body reads as it always did.

use super::super::{
    Source, Sub, Window, check_spec, check_spec_shape, refuse_a_window, refuse_foreign_flags,
    vendor_spec, window_from,
};

/// `fetch`'s arm: the SOURCE decides the whole grammar. Returns the `(spec, window)` pair `parse`
/// builds its `Args` from.
pub(in crate::cmd::data::hist) fn parse(
    sub: Sub,
    source: Option<Source>,
    spec: Option<String>,
    days: Option<String>,
    from: Option<String>,
    to: Option<String>,
    store: &Option<String>,
    engine: &Option<String>,
    addr: &Option<String>,
) -> Result<(Option<String>, Option<Window>), String> {
    Ok({
        // ⚠ ONE verb, and the SOURCE decides its whole grammar. A venue fetch takes a spec and
        // a window; `starter` takes NEITHER, because it is a fixed span this side does not
        // choose. Collapsing it lost nothing — the refusals that made it a separate subcommand
        // are all still here, keyed on the axis instead of on a verb name.
        // The local is an Option so the guard below can tell 'flag absent' from 'flag
        // given'; the axis itself has no third state — an omitted --source IS a venue.
        let resolved = source.unwrap_or(Source::Venue);
        match resolved {
            Source::Venue => {
                let spec = spec.ok_or(
                    "fetch needs a spec: VENUE:SYMBOL:INTERVAL, e.g. `vike-trader data history \
                         fetch binance:BTCUSDT:1h --days 180`, or a data vendor's \
                         VENDOR:MARKET:SYMBOL:INTERVAL (`tardis:binance-futures:BTCUSDT.P:1m`, \
                         `databento:GLBX.MDP3:ES:1m`, `yahoo:AAPL:1d`, \
                         `vike-archive:polymarket:<token id>:book`, \
                         `vike-events:polymarket:<token id>:all`) — or name a source that needs none \
                         (--source starter)",
                )?;
                match spec.split(':').next().and_then(vendor_spec) {
                    Some((counts, shape)) => check_spec_shape(&spec, counts, shape)?,
                    None => check_spec(&spec)?,
                }
                // ⚠ The MIRROR of `repair`'s `--addr` refusal, and it arrived with the route:
                // a VENUE fetch has no engine route, so a flag naming one would be silently
                // ignored — the shape this module refuses everywhere else rather than tolerating.
                refuse_foreign_flags(
                    sub,
                    &[("--store", store.is_some()), ("--engine", engine.is_some())],
                    &format!(
                        "those flags name a LOCAL store and the engine that opens it, and a VENUE \
                         fetch has no local route: history is fetched by the backend, once, into \
                         the store the datahub has open. Use --addr HOST:PORT (default \
                         {}) to say WHICH datahub — or --source starter, which DOES \
                         run locally and does take --store",
                        vike_config::DEFAULT_DATAHUB_ADDRESS
                    ),
                )?;
                (Some(spec), Some(window_from(days, from, to)?))
            }
            // Every fetch-shaped flag is REFUSED here rather than ignored: the dataset is a
            // FIXED span. A `--days 30` that quietly did nothing would leave an operator
            // believing they had downloaded a month.
            Source::Starter => {
                let (what, why) = (
                    "--source starter downloads the PUBLISHED dataset, whose series are fixed",
                    "the starter dataset is a fixed PUBLISHED span",
                );
                if spec.is_some() {
                    return Err(format!("that source takes no spec — {what}"));
                }
                refuse_a_window(sub, &days, &from, &to, why)?;
                // ⚠ The MIRROR of the `Source::Venue` arm's --store/--engine refusal above,
                // for the opposite reason: `--addr` is a VENUE fetch's route to a datahub, and
                // this source has no datahub in its path at all — the engine runs entirely on
                // THIS machine. A flag naming a remote datahub would be silently ignored,
                // which this module refuses everywhere else rather than tolerating.
                refuse_foreign_flags(
                    sub,
                    &[("--addr", addr.is_some())],
                    "that flag names a DATAHUB, and this source has no datahub route: \
                         the engine runs on THIS machine and writes into a store named with \
                         --store. Drop --source to fetch a venue instead, which DOES take --addr",
                )?;
                (None, None)
            }
        }
    })
}
