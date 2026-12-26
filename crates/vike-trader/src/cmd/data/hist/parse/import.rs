//! `data history import` — the arm of the per-subcommand `match` in `super` that holds its
//! grammar.
//!
//! Moved here verbatim from that function (code-layout phase 2, task 11); see
//! `fetch` for how the pieces fit.

use vike_model::time::epoch_ms_to_utc_date;

use super::super::{ImportArgs, Sub, Window, import, refuse_foreign_flags};

/// `import`'s arm: resolves the format, dataset, days and bars so `execute_import` has no parse
/// left in it. Returns the `(spec, window)` pair `parse` builds its `Args` from, and the
/// `ImportArgs` it carries.
#[expect(clippy::type_complexity, clippy::too_many_arguments)] // the `(spec, window)` pair and the struct; one parameter per flag
pub(in crate::cmd::data::hist) fn parse(
    spec: Option<String>,
    dataset: Option<String>,
    from: Option<String>,
    to: Option<String>,
    bars: Option<String>,
    dry_run: bool,
    verify: bool,
    yes: bool,
    replace_holed: bool,
    fetch: bool,
    concurrency: Option<String>,
    target: Option<vike_datahub_client::archive::ImportTarget>,
) -> Result<(Option<String>, Option<Window>, Option<ImportArgs>), String> {
    let import_args;
    // The import door refused every foreign flag above; what is left is to RESOLVE what it
    // takes, here, so that every rule a request could break without a directory is a usage
    // error before a socket opens — `get`'s reason. The server re-checks all of it: the
    // dataset and the bars through the same shared validators, the days after it resolves an
    // omitted bound.
    let (spec, window) = {
        let format = spec.ok_or(
            "import needs a FORMAT and a DATASET — e.g. `vike-trader data history import \
                 dukascopy-bi5 EURUSD --dry-run`. The FORMAT is an archive format the datahub \
                 advertises; the DATASET is ONE folder under <project>/market_data/imports/FORMAT/ \
                 on the DATAHUB's box",
        )?;
        if format.trim().is_empty() {
            return Err("import's FORMAT is EMPTY. Name an archive format the datahub \
                            advertises, such as dukascopy-bi5"
                .to_string());
        }
        let dataset = dataset.ok_or_else(|| {
            format!(
                "import needs a DATASET after the format: the vendor's own upper-case folder \
                     name under <project>/market_data/imports/{format}/ on the datahub's box — \
                     e.g. `vike-trader data history import {format} EURUSD --dry-run`"
            )
        })?;
        // The wire's own validator — the one the client runs before it sends and the server
        // runs at its door — so a name that can never be a dataset is refused HERE, as a usage
        // error, rather than one round trip later.
        vike_datahub_client::archive::validate_import_dataset(&dataset)?;
        let from_day = from.as_deref().map(|raw| import::parse_day("--from", raw)).transpose()?;
        let to_day = to.as_deref().map(|raw| import::parse_day("--to", raw)).transpose()?;
        if let (Some(f), Some(t)) = (from_day, to_day)
            && f > t
        {
            return Err(format!(
                "--from ({}) is AFTER --to ({}) — both are inclusive days, and an inverted \
                     window holds none. Pass them the other way round.",
                epoch_ms_to_utc_date(f),
                epoch_ms_to_utc_date(t)
            ));
        }
        // Refused rather than read one way or the other — the wire's own rule
        // (`vike_datahub_client::archive::validate_import_window`), here so it is a usage error.
        if verify && !dry_run {
            return Err("--verify is a mode of --dry-run: it decodes every importable file and \
                            writes nothing, and this line is an import. Add --dry-run to verify, \
                            or drop --verify to import"
                .to_string());
        }
        // Only Dukascopy's lane derives bars unasked. A format this side has no row for asks for none:
        // bars built from its rows may not be the venue's own, so a user gets them by naming them.
        let bars = match bars.as_deref() {
            None if format != vike_data::archive_day::DUKASCOPY_BI5_FORMAT => Vec::new(),
            raw => import::parse_bars(raw)?,
        };
        let fetch = import::fetch::parse(fetch, concurrency.as_deref(), from_day, to_day)?;
        import_args = Some(ImportArgs {
            format,
            dataset,
            from_day,
            to_day,
            bars,
            dry_run,
            verify,
            yes,
            replace_holed,
            target,
            file: None,
            fetch,
            fills_symbol: None,
        });
        (None, None)
    };
    Ok((spec, window, import_args))
}

/// `import binance-my-trades --file PATH --symbol S`'s arm (`super::super::import::EXEC_FILLS_FORMAT`): a venue
/// account's trade-history export, SENT from this machine, so there is no dataset, no window, no bars and no dry run;
/// the format decides the venue. `foreign` is an archive import's own flags, each with whether it was given; any given
/// is refused by name.
pub(in crate::cmd::data::hist) fn fills(
    format: Option<String>,
    dataset: Option<String>,
    file: Option<std::path::PathBuf>,
    symbol: Option<String>,
    foreign: &[(&str, bool)],
) -> Result<ImportArgs, String> {
    let format = format.unwrap_or_default();
    // The import door's own refusal: a DATASET is a folder on the datahub's box, and the export is the file --file
    // sends from this machine, imported once, whole, so no archive flag of the door applies either.
    let mut given = vec![("a DATASET", dataset.is_some())];
    given.extend_from_slice(foreign);
    refuse_foreign_flags(
        Sub::Import,
        &given,
        "a trade-history export is SENT by --file and imported once, whole, under the fill window's key: there is \
         no dataset, no window, no bar, no plan and no confirmation to ask for",
    )?;
    let file = file.ok_or_else(|| {
        format!("`import {format}` needs --file PATH, the trade-history export on this machine")
    })?;
    let symbol = symbol.ok_or_else(|| {
        format!(
            "`import {format}` needs --symbol SYMBOL, the series the export's fills are kept under"
        )
    })?;

    Ok(ImportArgs {
        format,
        dataset: String::new(),
        from_day: None,
        to_day: None,
        bars: Vec::new(),
        dry_run: false,
        verify: false,
        yes: false,
        replace_holed: false,
        target: None,
        file: Some(file),
        fetch: None,
        fills_symbol: Some(symbol),
    })
}

/// `import csv-bars --file PATH`'s arm: the file is SENT from this machine (decision 0272), so there is
/// no dataset, no window and no month cut, and nothing an archive import's own flags change exists.
/// `foreign` is those flags, each with whether it was given; any given is refused by name. `csv-bars`
/// alone takes `--file`: the import door refused it for every other format already.
pub(in crate::cmd::data::hist) fn upload(
    format: Option<String>,
    dataset: Option<String>,
    file: std::path::PathBuf,
    dry_run: bool,
    target: Option<vike_datahub_client::archive::ImportTarget>,
    foreign: &[(&str, bool)],
) -> Result<ImportArgs, String> {
    if let Some(dataset) = dataset {
        return Err(format!(
            "--file sends a file from this machine, so `import csv-bars` takes no DATASET \
             ('{dataset}'): drop it, or drop --file to read a folder on the datahub's box"
        ));
    }
    if let Some((flag, _)) = foreign.iter().find(|(_, given)| *given) {
        return Err(format!(
            "{flag} does not apply to --file: an upload stores the whole file as a NEW series and \
             asks no confirmation, since it can neither add to nor replace one. --dry-run shows \
             how the datahub reads the file and stores nothing"
        ));
    }
    Ok(ImportArgs {
        format: format.unwrap_or_default(),
        dataset: String::new(),
        from_day: None,
        to_day: None,
        bars: Vec::new(),
        dry_run,
        verify: false,
        yes: false,
        replace_holed: false,
        target,
        file: Some(file),
        fetch: None,
        fills_symbol: None,
    })
}
