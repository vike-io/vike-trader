//! `data history get` — the arm of the per-subcommand `match` in `super` that holds its
//! grammar.
//!
//! Moved here verbatim from that function (code-layout phase 2, task 11); see
//! `fetch` for how the pieces fit. The module this verb's pure half lives in is `super::super::get`.

use vike_datahub_client::series_filter::FilterSeries;

use super::super::{
    GetArgs, Sub, Window, export, get, refuse_an_account_kind_on_a_read, refuse_foreign_flags,
};

/// `get`'s arm: resolves the spec, the REQUIRED window and the row ceiling before a socket is
/// opened. Returns the `(spec, window)` pair `parse` builds its `Args` from, and the `GetArgs` it
/// carries.
#[expect(clippy::too_many_arguments)] // one parameter per local the arm read inside `parse`
#[expect(clippy::type_complexity)] // the arm's `(spec, window)` pair plus the struct it builds
pub(in crate::cmd::data::hist) fn parse(
    sub: Sub,
    filter: &FilterSeries,
    class: bool,
    partial_only: bool,
    spec: Option<String>,
    days: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<String>,
    get_render: Option<get::Render>,
    lane: Option<String>,
) -> Result<(Option<String>, Option<Window>, Option<GetArgs>), String> {
    let get_args;
    let (spec, window) = {
        // ⚠ **THE ACCOUNT-KIND REFUSAL COMES FIRST, and the ORDER is the point.** This verb
        // takes no `--kind` at all, so the obvious answer to one is "that flag belongs to a
        // listing". For an ACCOUNT kind that answer would be a fact about this verb's shape
        // standing in front of a fact about the PLANE — §9.3.2's rule is that your fills,
        // orders, funding payments and equity are not `data`'s to serve, and an operator who
        // asked for them must meet that sentence rather than a flag-placement note. It is the
        // same sentence `ls --kind` and `gate --require-kind` give, from the one function that
        // spells it ([`refuse_an_account_kind_on_a_read`]).
        if let Some(kind) = filter.kind.as_deref() {
            refuse_an_account_kind_on_a_read(kind)?;
            return Err(format!(
                "--kind does not apply to `get`: it reads BARS, and the bar step is the \
                     spec's THIRD part ({kind:?} would be a different row shape — a quote, a \
                     print or a book level — which this verb does not serve). \
                     `vike-trader data history ls --kind {kind}` lists what the store holds of it"
            ));
        }
        refuse_foreign_flags(
            sub,
            &[
                ("--venue", filter.venue.is_some()),
                ("--name", filter.name.is_some()),
                ("--asset-class", class),
                ("--partial-only", partial_only),
            ],
            "that flag narrows or annotates a LISTING, and this verb reads ONE series named \
                 EXACTLY by its spec — there is nothing here to filter. `vike-trader data history ls` \
                 is the verb those flags belong to",
        )?;
        let spec = spec.ok_or(
            "get needs a spec: VENUE:SYMBOL:INTERVAL, e.g. `vike-trader data history get \
                 binance:BTCUSDT:1h --days 7 --limit 20`. This verb reads ONE bar series; \
                 `vike-trader data history ls` is how you find out which ones a store holds",
        )?;
        let spec = get::parse_spec(&spec)?;
        export::refuse_a_lane_on_funding(Some(&spec.interval), lane.as_deref())?;
        // ⚠ §8.2's cost guard, both halves, at PARSE time — before a socket is opened, for
        // `gate`'s stated reason: nothing here is forwarded, so the far side could never
        // refuse it, and a request that can never be honoured must not cost a connection to
        // discover.
        let window = get::parse_window(days.as_deref(), from.as_deref(), to.as_deref())?;
        let limit_defaulted = limit.is_none();
        let limit = get::parse_limit(limit.as_deref())?;
        get_args = Some(GetArgs {
            spec,
            window,
            limit,
            limit_defaulted,
            // Present by construction: the match above builds one for every `Sub::Get`.
            render: get_render.expect("`parse` resolves a Render for every Sub::Get"),
            source: lane,
        });
        (None, None)
    };
    Ok((spec, window, get_args))
}
