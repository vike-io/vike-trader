use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// 2025-08-09T13:00:00Z.
    const ANCHOR: i64 = 1_754_744_400;

    #[test]
    fn days_resolves_the_periodic_shape_and_start_end_the_ad_hoc_one() {
        let trailing = resolve_window(Some("30"), None, None, ANCHOR + 59).unwrap();
        assert!(!trailing.pinned);
        assert_eq!(trailing.days, 30);
        assert_eq!(trailing.anchor_secs, ANCHOR, "the clock is hour-floored");

        let ranged = resolve_window(None, Some("2025-08-01"), Some("2025-08-08"), ANCHOR).unwrap();
        assert!(ranged.pinned, "an ad-hoc range pins BOTH ends — the endpoint serves past --end");
        assert_eq!(ranged.days, 7);
    }

    #[test]
    fn the_two_run_shapes_are_never_mixed_or_guessed_at() {
        for (d, s, e) in [
            (Some("7"), Some("2025-08-01"), Some("2025-08-08")),
            (Some("7"), Some("2025-08-01"), None),
            (Some("7"), None, Some("2025-08-08")),
        ] {
            assert_eq!(
                resolve_window(d, s, e, ANCHOR),
                Err(RefusalBackfillBin::VikedataDaysWithRange)
            );
        }
        assert_eq!(
            resolve_window(None, Some("2025-08-01"), None, ANCHOR),
            Err(RefusalBackfillBin::VikedataStartNeedsEnd)
        );
        assert_eq!(
            resolve_window(None, None, Some("2025-08-08"), ANCHOR),
            Err(RefusalBackfillBin::VikedataEndNeedsStart)
        );
        assert_eq!(
            resolve_window(None, None, None, ANCHOR),
            Err(RefusalBackfillBin::VikedataNoRunShape)
        );
    }

    #[test]
    fn a_zero_or_non_numeric_days_is_a_usage_error_rather_than_an_empty_window() {
        assert_eq!(
            resolve_window(Some("0"), None, None, ANCHOR),
            Err(RefusalBackfillBin::VikedataDaysZero)
        );
        for days in ["-3", "thirty"] {
            assert_eq!(
                resolve_window(Some(days), None, None, ANCHOR),
                Err(RefusalBackfillBin::VikedataDaysNotANumber { days: days.to_string() })
            );
        }
    }

    // ---- the SCHEDULED shape -----------------------------------------------------------------

    fn scheduled(catch_up: Option<&str>) -> WindowArgs<'_> {
        WindowArgs { schedule: true, catch_up, ..WindowArgs::default() }
    }

    #[test]
    fn the_scheduled_shape_plans_the_declared_ladders_over_complete_utc_days() {
        let RunPlan::Scheduled { windows } = resolve_plan(&scheduled(Some("3")), ANCHOR).unwrap()
        else {
            panic!("--schedule must plan the scheduled shape");
        };
        assert_eq!(windows.len(), 3);
        assert!(windows.iter().all(|w| w.pinned && w.days == 1), "{windows:?}");
        assert!(
            windows.iter().all(|w| w.anchor_secs < ANCHOR - 13 * 3_600),
            "the still-filling day is never planned: {windows:?}"
        );
        // The look-back defaults to one day rather than to nothing or to everything.
        let RunPlan::Scheduled { windows } = resolve_plan(&scheduled(None), ANCHOR).unwrap() else {
            panic!("default catch-up must still be the scheduled shape");
        };
        assert_eq!(windows.len(), DEFAULT_CATCH_UP as usize);
    }

    /// ⚠ THE refusal the schedule's safety rests on. `--schedule --days 30` would be the sliding
    /// trailing window the grid exists to replace, wearing the safe shape's name — and the shared
    /// hours of two firings land TWICE, because idempotency is per commit KEY, never per row.
    #[test]
    fn a_scheduled_run_cannot_be_handed_a_boundary_of_any_kind() {
        for (flag, args) in [
            ("--days", WindowArgs { days: Some("30"), ..scheduled(None) }),
            ("--start", WindowArgs { start: Some("2025-08-01"), ..scheduled(None) }),
            ("--end", WindowArgs { end: Some("2025-08-08"), ..scheduled(None) }),
        ] {
            assert_eq!(
                resolve_plan(&args, ANCHOR),
                Err(RefusalBackfillBin::VikedataScheduleWithBoundary { flag })
            );
        }
    }

    /// …and it cannot be handed a LADDER either: the polled set is the settings rows', and a unit file
    /// retyping one would be a second copy of the row in the place least likely to be revisited.
    #[test]
    fn a_scheduled_run_cannot_be_handed_an_axis_or_a_grading() {
        for (flag, args) in [
            ("--axis", WindowArgs { axis: Some("tier"), ..scheduled(None) }),
            ("--grading", WindowArgs { grading: Some("unrealized"), ..scheduled(None) }),
        ] {
            assert_eq!(
                resolve_plan(&args, ANCHOR),
                Err(RefusalBackfillBin::VikedataScheduleWithLadder { flag })
            );
        }
    }

    /// The two bounds are the schedule's own refusals (their words are pinned in
    /// `crates/vike-backfill/src/vikedata/schedule_tests.rs`); this bin carries them.
    #[test]
    fn the_look_back_belongs_to_the_scheduled_shape_and_is_bounded() {
        let orphan = resolve_plan(
            &WindowArgs { catch_up: Some("3"), days: Some("7"), ..WindowArgs::default() },
            ANCHOR,
        );
        assert_eq!(orphan, Err(RefusalBackfillBin::VikedataCatchUpNeedsSchedule));

        let over = (MAX_CATCH_UP + 1).to_string();
        for catch_up in ["0", over.as_str()] {
            let refused = resolve_plan(&scheduled(Some(catch_up)), ANCHOR);
            assert!(
                matches!(refused, Err(RefusalBackfillBin::VikedataScheduleRefused { .. })),
                "{catch_up}: {refused:?}"
            );
        }
        assert_eq!(
            resolve_plan(&scheduled(Some("many")), ANCHOR),
            Err(RefusalBackfillBin::VikedataCatchUpNotANumber {
                catch_up: "many".to_string(),
                max: MAX_CATCH_UP
            })
        );
    }

    /// The manual shapes still resolve exactly one operator-chosen ladder, and the axis/grading
    /// parsing that moved into `resolve_plan` still refuses a guess rather than defaulting.
    #[test]
    fn a_manual_run_resolves_one_ladder_and_refuses_an_unknown_spelling() {
        let plan = resolve_plan(
            &WindowArgs {
                axis: Some("pnl"),
                grading: Some("unrealized"),
                start: Some("2025-08-01"),
                end: Some("2025-08-08"),
                ..WindowArgs::default()
            },
            ANCHOR,
        )
        .unwrap();
        let RunPlan::AdHoc { axis, grading, window } = plan else { panic!("{plan:?}") };
        assert_eq!((axis, grading), (Axis::Pnl, Grading::Unrealized));
        assert!(window.pinned);

        let bad_axis = WindowArgs { axis: Some("SIZE"), days: Some("7"), ..WindowArgs::default() };
        assert_eq!(
            resolve_plan(&bad_axis, ANCHOR),
            Err(RefusalBackfillBin::VikedataAxisUnknown { axis: "SIZE".to_string() })
        );
        let bad_grading =
            WindowArgs { grading: Some("realized-pit"), days: Some("7"), ..WindowArgs::default() };
        assert_eq!(
            resolve_plan(&bad_grading, ANCHOR),
            Err(RefusalBackfillBin::VikedataGradingUnknown { grading: "realized-pit".to_string() })
        );
        // …and a run with no window shape at all is refused as such (its text names all three).
        assert_eq!(
            resolve_plan(&WindowArgs::default(), ANCHOR),
            Err(RefusalBackfillBin::VikedataNoRunShape)
        );
    }

    /// `--since` plans the grid's own cells from that day, which is what makes a refill the timer's keys.
    #[test]
    fn a_refill_plans_the_grid_from_its_day() {
        let args =
            WindowArgs { since: Some("2025-08-01"), until: Some("2025-08-03"), ..scheduled(None) };
        let RunPlan::Scheduled { windows } = resolve_plan(&args, ANCHOR).unwrap() else {
            panic!("--since is the scheduled shape");
        };
        assert_eq!(windows.len(), 3);
        assert!(windows.iter().all(|w| w.pinned && w.days == 1), "{windows:?}");
        let bad = WindowArgs { since: Some("August"), ..scheduled(None) };
        assert!(matches!(
            resolve_plan(&bad, ANCHOR),
            Err(RefusalBackfillBin::VikedataScheduleRefused { .. })
        ));
    }

    fn rows(
        cohorts: Option<&str>,
        bars: Option<&str>,
        funding: Option<&str>,
    ) -> vike_config::Config {
        vike_config::Config {
            vikedata_hl_cohorts: cohorts.map(str::to_string),
            vikedata_hl_bars: bars.map(str::to_string),
            vikedata_hl_funding: funding.map(str::to_string),
            ..vike_config::Config::default()
        }
    }

    /// The rows with `config.vikedata_hl_open_interest` set to `open_interest`.
    fn with_open_interest(config: vike_config::Config, open_interest: &str) -> vike_config::Config {
        vike_config::Config { vikedata_hl_open_interest: Some(open_interest.to_string()), ..config }
    }

    /// ⚠ Unset rows poll NOTHING: no install starts spending the vendor's meter by itself.
    #[test]
    fn unset_rows_poll_nothing() {
        let windows = scheduled_windows(ANCHOR, 3).unwrap();
        assert!(polled(&rows(None, None, None), &windows, None, None).unwrap().is_empty());
    }

    /// A ladder is fetched once per grid DAY (its key is the day); bars and funding once over the whole span,
    /// `[first day 00:00, the day after the last)`, funding's end inclusive; `--kind` and `--asset` narrow it.
    #[test]
    fn the_rows_become_one_fetch_per_ladder_day_and_one_per_series() {
        let windows = scheduled_windows(ANCHOR, 3).unwrap();
        let config = rows(
            Some("BTC:size/realized,kBONK:pnl/unrealized"),
            Some("BTC:1h,kBONK:4h"),
            Some("MEME"),
        );
        let all = polled(&config, &windows, None, None).unwrap();
        assert_eq!(all.len(), 2 * 3 + 2 + 1);
        let start = windows[0].start_secs * 1_000;
        let end = (windows[2].anchor_secs + 3_600) * 1_000;
        assert!(all.contains(&Attempt::Bars {
            coin: "kBONK".into(),
            interval: "4h".into(),
            start_ms: start,
            end_ms: end
        }));
        assert!(all.contains(&Attempt::Funding {
            coin: "MEME".into(),
            start_ms: start,
            end_ms: end - 1
        }));
        let cohorts = polled(&config, &windows, Some("cohorts"), Some("kBONK")).unwrap();
        assert_eq!(cohorts.len(), 3);
        assert!(cohorts.iter().all(
            |a| matches!(a, Attempt::Cohort { ladder, .. } if ladder.label() == "pnl/unrealized")
        ));
        assert!(polled(&config, &windows, Some("funding"), Some("BTC")).unwrap().is_empty());
    }

    /// The open interest row is one panel fetch per coin over the whole span, `[first day 00:00, the day after the
    /// last)`, its end EXCLUSIVE as the panel's wire reads it; `--kind open_interest` and `--asset` narrow it, and
    /// no other kind polls it.
    #[test]
    fn the_open_interest_row_becomes_one_fetch_per_coin_over_the_span() {
        let windows = scheduled_windows(ANCHOR, 3).unwrap();
        let config = with_open_interest(rows(None, None, Some("MEME")), "BTC,kPEPE");
        let all = polled(&config, &windows, None, None).unwrap();
        assert_eq!(all.len(), 1 + 2);
        let start = windows[0].start_secs * 1_000;
        let end = (windows[2].anchor_secs + 3_600) * 1_000;
        assert!(all.contains(&Attempt::OpenInterest {
            coin: "kPEPE".into(),
            start_ms: start,
            end_ms: end
        }));
        assert_eq!(
            polled(&config, &windows, Some("open_interest"), Some("BTC")).unwrap(),
            vec![Attempt::OpenInterest { coin: "BTC".into(), start_ms: start, end_ms: end }]
        );
        assert!(polled(&config, &windows, Some("funding"), Some("BTC")).unwrap().is_empty());
        let refused =
            polled(&with_open_interest(rows(None, None, None), "BTC:1h"), &windows, None, None);
        assert!(
            matches!(
                refused,
                Err(RefusalBackfillBin::VikedataRowRefused {
                    key: "vikedata_hl_open_interest",
                    ..
                })
            ),
            "{refused:?}"
        );
    }

    /// An item the run cannot honour refuses the run, naming the row: never a part of the set skipped in silence.
    #[test]
    fn an_item_that_names_no_ladder_or_no_bar_step_refuses_the_run() {
        let windows = scheduled_windows(ANCHOR, 1).unwrap();
        for (config, key) in [
            (rows(Some("BTC:size/unrealized"), None, None), "vikedata_hl_cohorts"),
            (rows(Some("BTC:volume/realized"), None, None), "vikedata_hl_cohorts"),
            (rows(None, Some("BTC:1w"), None), "vikedata_hl_bars"),
            (rows(None, Some("BTC:60t"), None), "vikedata_hl_bars"),
            (rows(None, None, Some("BTC:1h")), "vikedata_hl_funding"),
        ] {
            assert!(
                matches!(polled(&config, &windows, None, None), Err(RefusalBackfillBin::VikedataRowRefused { key: k, .. }) if k == key),
                "{key}"
            );
        }
    }

    /// ⚠ data.vike.io removed `realized-pit` on 2026-12-18: a row still naming it refuses the run, naming the row
    /// and saying the item must be deleted, never skipped while the rest of the row is fetched.
    #[test]
    fn a_row_naming_the_removed_realized_pit_grading_refuses_the_run_saying_so() {
        let windows = scheduled_windows(ANCHOR, 1).unwrap();
        let config = rows(Some("BTC:size/realized,BTC:pnl/realized-pit"), Some("BTC:1h"), None);
        let refused = polled(&config, &windows, None, None).unwrap_err();
        assert!(
            matches!(
                refused,
                RefusalBackfillBin::VikedataRowRefused { key: "vikedata_hl_cohorts", .. }
            ),
            "{refused:?}"
        );
        let text = refused.rendered();
        for words in ["config.vikedata_hl_cohorts", "BTC:pnl/realized-pit", "removed", "delete"] {
            assert!(text.contains(words), "{words:?} missing from: {text}");
        }
    }

    fn parsed(v: &[&str]) -> Result<Args, vike_utility::cli::CliExit> {
        crate::cli::try_parse_from("vikedata_backfill", v.iter().copied())
    }

    /// The deployed unit's ExecStart (`deploy/vike-cohort-collector@.service`), in both spellings.
    #[test]
    fn the_deployed_schedule_line_reads_in_both_spellings() {
        for argv in [
            &["--exchange", "hyperliquid", "--schedule", "--catch-up", "3", "--store", "/srv/hist"]
                [..],
            &["--exchange=hyperliquid", "--schedule", "--catch-up=3", "--store=/srv/hist"][..],
        ] {
            let a = parsed(argv).expect("the deployed line parses");
            assert_eq!(a.asset, None, "the timer names no coin: the rows do");
            assert!(a.schedule && !a.panel);
            assert_eq!(a.catch_up.as_deref(), Some("3"));
            assert_eq!(a.store.as_deref(), Some("/srv/hist"));
            assert_eq!(a.exchange, DEFAULT_EXCHANGE);
        }
        // The refill shapes the runbook types.
        let a = parsed(&[
            "--schedule",
            "--since",
            "2026-09-08",
            "--until",
            "2026-09-25",
            "--kind",
            "funding",
            "--asset",
            "MEME",
        ])
        .expect("a narrowed refill parses");
        assert_eq!(
            (a.since.as_deref(), a.until.as_deref()),
            (Some("2026-09-08"), Some("2026-09-25"))
        );
        assert_eq!((a.kind.as_deref(), a.asset.as_deref()), (Some("funding"), Some("MEME")));
        let a = parsed(&["--schedule", "--kind", "open_interest"])
            .expect("the open interest kind parses");
        assert_eq!(a.kind.as_deref(), Some("open_interest"));
    }

    /// The refill flags belong to the scheduled shape, a look-back and a refill are one or the other, a kind is
    /// one of three words, and data.vike.io's routes are Hyperliquid's alone.
    #[test]
    fn the_schedule_flags_combine_only_as_the_grid_allows() {
        for argv in [
            &["--asset", "BTC", "--since", "2026-09-08"][..],
            &["--schedule", "--since", "2026-09-08", "--catch-up", "3"][..],
            &["--schedule", "--until", "2026-09-25"][..],
            &["--schedule", "--kind", "trades"][..],
            &["--asset", "BTC", "--kind", "bars", "--days", "3"][..],
            &["--schedule", "--exchange", "bybit"][..],
        ] {
            assert_eq!(parsed(argv).expect_err("refused").code, 2, "{argv:?}");
        }
    }

    /// The `--asset` is required but with `--schedule`, and every other manual flag reads.
    #[test]
    fn asset_is_required_and_the_manual_flags_read() {
        let e = parsed(&["--days", "7"]).expect_err("--asset is required");
        assert_eq!(e.code, 2);
        assert!(e.text.contains("--asset"), "{}", e.text);
        let a = parsed(&[
            "--asset",
            "BTC",
            "--exchange",
            "hyperliquid",
            "--axis",
            "pnl",
            "--grading",
            "unrealized",
            "--start",
            "2026-04-01",
            "--end",
            "2026-04-08",
            "--api-base",
            "http://h/v1",
            "--panel",
        ])
        .expect("every manual flag parses");
        assert_eq!(a.exchange, "hyperliquid");
        assert_eq!((a.axis.as_deref(), a.grading.as_deref()), (Some("pnl"), Some("unrealized")));
        assert_eq!(a.api_base.as_deref(), Some("http://h/v1"));
        assert!(a.panel);
    }

    #[test]
    fn an_unknown_flag_is_rejected_rather_than_ignored() {
        // The `--stroe /data` class: a lookup-shaped parser writes to the default store in silence.
        let e = parsed(&["--asset", "BTC", "--stroe", "/data"]).expect_err("a typo must not run");
        assert_eq!(e.code, 2);
        assert!(e.text.contains("--stroe"), "{}", e.text);
        // A switch given a value is refused too (`--schedule=1`).
        assert!(parsed(&["--asset", "BTC", "--schedule=1"]).is_err());
    }

    #[test]
    fn api_base_defaults_to_the_vendor_root() {
        assert_eq!(api_base(None), VIKEDATA_BASE);
        assert_eq!(api_base(Some("http://h/v1")), "http://h/v1");
    }
}

/// **The declared credential SCOPE, exercised through this binary's own resolver**: both halves,
/// and why they exist, are `crate::cli::assert_scope_covers_its_read`'s.
#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn the_declared_scope_covers_the_name_this_binary_reads() {
        crate::cli::assert_scope_covers_its_read(&SCOPE, api_key);
    }
}
