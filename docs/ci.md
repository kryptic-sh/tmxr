# CI and release

`.github/workflows/ci.yml` runs checks on pull requests, pushes to `main`, `v*`
tags and by hand, on [kryptic-sh/actions](https://github.com/kryptic-sh/actions)
pinned by commit. `ci-scope.py` picks the check jobs a pull request needs, and
`CI result` fails unless every picked one succeeded; its self-test needs cargo
on every event, and a missing one would turn `tag-release status` red rather
than pass silently. Weekly `cron.yml` runs `cargo deny`.

## Release

Pushing a `v*` tag publishes. `preflight`, `build` and `install-packages` run on
every non-pull-request run, so packaging is proved before a tag. Then, on the
tag:

1. `github-release` creates the release with every leg's archives, packages and
   checksums at once.
2. `publish-crates` and `alpine` (the `.apk`, generated, so there is no APKBUILD
   template) run in parallel.
3. `aur-bin`, `brew-tap` and `scoop-bucket` run once both succeeded. A
   prerelease skips `alpine` and these three.

The app is `tmxr-cli` on crates.io (`tmxr` is taken there); the binary and
packages are `tmxr`. Package metadata comes from its `Cargo.toml`
(`[package.metadata.kryptic]`).

- Recover a failed release with "Re-run failed jobs". `github-release` does not
  overwrite, so a full re-run fails there rather than replace published binaries
  and break their checksums (not yet seen in a real re-run).
- `rehearse-release` dry-runs the publishing on each push to `main`. On the bump
  commit, before its tag, the AUR, Homebrew and Scoop dry runs are skipped, as
  the release they read does not exist yet.
- `publish-crates`, `aur-bin`, `brew-tap` and `scoop-bucket` run in the
  `release` environment, restricted to `v*` tags. It holds no secrets and the
  repository has none, so they use the organisation's
  ([open](backlog/release-secrets.md)).

## Dependencies

`generic-array` stays at 0.14.7: `crypto-common` 0.1.7, through termwiz's
`sha2`, requires exactly that.
