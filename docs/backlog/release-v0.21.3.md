# Finish and cut release v0.21.3

2026-12-30

The `v0.21.3` BCTP cut was paused for a session wrap-up after Part 1 (dependency
updates) passed independent review (0 blockers, 0 nits) and before its full
workspace gate completed.

- **Parked branch:** `park/release-v0.21.3` (`30fdf99`, pushed to `origin`),
  holding `build(deps): update dependencies` (`Cargo.lock` and
  `fuzz/Cargo.lock`, keeping `generic-array` at `0.14.7`).
- **Pending CI verdicts on `main` (`ed5be9e`):** CI run `52645873588` and Fuzz
  run `52645873659` were still queued/in progress at wrap-up.

## What is left

1. Confirm `ed5be9e` CI and Fuzz runs are green.
2. Rebase/cherry-pick `park/release-v0.21.3` (`30fdf99`) onto `main`, run the
   full workspace gate on it (and delete this backlog item + parked branch once
   the cut completes).
3. Run Part 2 of BCTP via coder + reviewer: bump `[workspace.package].version`
   and all six internal `tmxr-*` pins in `Cargo.toml` to `0.21.3`, regenerate
   `Cargo.lock` and `fuzz/Cargo.lock` (verifying only `tmxr-*` versions
   changed), audit and roll `CHANGELOG.md` `## [Unreleased]` into
   `## [0.21.3] - YYYY-MM-DD` with updated bottom compare links, run the full
   workspace gate, and commit `chore: bump version`.
4. Push `main` (without the tag), wait for green CI on the bump commit, then tag
   and push `v0.21.3` and verify every release/publish job lands.
