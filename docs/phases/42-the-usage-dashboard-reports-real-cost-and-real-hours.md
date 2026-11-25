# Phase 42 — the usage dashboard reports real cost and real hours (feat/fleet-session-dir)

**Done.** Three user reports about the usage dashboard (`ctrl+x u`), plus the bucketing they needed.

- **A row keeps its own cost and tokens under every metric.** `rows_of` used to collapse each
  breakdown line into one `f64`, chosen by the metric and printed in *both* numeric columns. A
  Tokens-mode table therefore printed a token count under `$` and a cost under `tokens` — whichever
  was not the sort key was simply the other field of a tuple built for one. It now returns
  `Vec<Row>` (`key`, `label`, `cost`, `tokens`); `Row::value(metric)` is only the sort/share basis,
  so the table always prints the row's real cost and its real token count.
- **"Past 24h" is bucketed per hour.** `rally-core`'s `provider_usage` gained `hourly()`, next to
  `daily()`: one bucket per local wall-clock hour, keyed `YYYY-MM-DD HH:00`, with empty hours
  present so the axis stays continuous, and a DST day holding 23 or 25 buckets rather than a gap.
  The summing loop both share moved into `fill()`, so sessions are counted the same way in both.
  `UsageView` carries an `hourly: bool` and `x_label()` ticks a day label as `11-22` and an hour
  label as `14:00`.
- **The chart reads as bars.** It was an area chart that filled every column, so two buckets looked
  like one wall. Each bucket now gets an equal column slot, a slot with room for a gutter centres a
  bar capped at `MAX_BAR = 4` columns, and a bar is a `█` body under a `▀` cap so its height is
  what the eye reads. More buckets than half the width still falls back to one column per sample.

Files: `crates/rally-tui/src/ui/usage_view.rs` (`Row`, `rows_of`, `x_label`, `hourly`),
`crates/rally-tui/src/ui/chart.rs` (`MAX_BAR`, `grid`), `crates/rally-tui/src/app/usage.rs`,
`crates/rally-core/src/provider_usage.rs` (`hourly`, `fill`),
`crates/rally-tui/src/app/usage_tests.rs`.

Tests added:
- `ui::usage_view::tests::a_breakdown_row_keeps_its_own_cost_and_tokens_under_every_metric` — the
  Tokens view still prints the row's own `$` figure and the Cost view still prints its tokens.
- `ui::usage_view::tests::an_hourly_series_renders_clock_ticks_and_hourly_day_rows` — an hourly
  series ticks `14:00`, and its day rows carry the hour label.
- `app::usage_tests::the_breakdown_cost_column_shows_cost_in_tokens_mode`,
  `app::usage_tests::the_24h_range_is_bucketed_per_hour_and_longer_ranges_per_day`,
  `app::usage_tests::an_unpriced_model_makes_the_cache_saving_unknown_not_zero`,
  `app::usage_tests::the_usage_price_table_never_invents_a_cache_price`.
- `rally-core` `provider_usage`:
  `hourly_buckets_cover_each_hour_contiguously_and_label_the_clock`,
  `hourly_buckets_use_the_local_clock_in_a_non_utc_timezone`,
  `filter_provider_rebuckets_an_hourly_series_too`.
- `chart.rs` helpers `ink`, `bottom_runs` and `height` assert the bar shape and the gutter, and a
  bar is never wider than `MAX_BAR`.

Tests run: `cargo test -p rally-tui --lib -- usage` — **37 passed**, 0 failed.
- NOT committed/pushed — pending human validation.
