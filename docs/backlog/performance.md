# Copy mode and process lookups cost more than they need

2026-10-18

- Entering copy mode copies the whole history (`copy::model::snapshot_linked`):
  30-38 MB for 50000 lines of 80 columns (2026-10-24), about 5 ms (2026-10-21,
  not timed since).
- On Windows `util::refresh_commands` snapshots every process each
  `status-interval`, about 5 ms with 348 processes.
- `#{pane_current_path}` inspects the process on every expansion; a release
  build showed no measurable cost on Windows. Not cached, as
  `split-window -c '#{pane_current_path}'` would then miss a `cd`.
