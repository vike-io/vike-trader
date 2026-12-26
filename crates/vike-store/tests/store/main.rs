//! Gate for the DataFusion+Parquet HistoryStore: bars round-trip bit-for-bit, ts-range filtering,
//! ingest idempotency + the manifest file-index, `resample_*_to_bars` == the parity-tested
//! consolidator, and (slice 4) `date=` partitioning + compaction + retention.

mod bar_days;
mod bar_newest_write;
mod bulk;
mod common;
mod compaction;
mod depth_and_budget;
mod grouped_coverage_recorder;
mod grouped_series;
mod inventory_and_delete;
mod live_rec_marker;
mod manifest_and_rebuild;
mod market_dimension;
mod path_golden;
mod repair;
mod replace_day;
mod round_trip;
mod source_dimension;
mod superseding_commits;
mod supersession_policy;
mod tick_series_days;
mod wal_and_maintenance;

mod grouped_compaction;
mod manifest_delta;
mod manifest_memo;
mod parquet_export;
mod recording_golden;
mod supersede_refusal;
mod write_granularity_ab;
mod writer_measured;
