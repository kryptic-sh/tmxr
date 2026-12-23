# CI workflow cleanups

2026-12-12

- The `windows` job puts an `unzip.cmd` shim over `tar.exe` in front of `PATH`,
  because `windows-latest` dropped `unzip` (actions/runner-images#15504) and
  `rhysd/action-setup-vim` needs it. Remove it once either is fixed.
- `build` and `test-conpty` set the toolchain up by hand
  (`setup-rust-toolchain`, `rustup update`, `rust-cache`); `rust-setup` now
  covers Windows and macOS, so they can move.
- `tag-release-status` runs only on a tag `push`, so a release re-run by
  `workflow_dispatch` from a tag gets no verdict job: drop the event test from
  its `if`.
