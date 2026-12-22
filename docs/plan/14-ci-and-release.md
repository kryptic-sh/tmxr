# 14 — CI and release

## Template

hrdr's pipeline is the org's newest and most complete
(`hrdr/.github/workflows/ci.yml`, which itself "mirrors gpur's release
process"). tmxr copies its shape. The sibling repos differ only in which
packaging channels they ship; hrdr's set is the superset for a CLI app.

## Phase 1 — now (scaffold)

Checks only, no deploy steps. `.github/workflows/ci.yml`, triggered on
`pull_request`, `push` to `main` and `v*` tags, and `workflow_dispatch`:

Every check that runs on more than one OS is a step of one job per OS (`linux`,
`windows` and `macos`), because macOS runners are scarce and a job per check
queues for one each time. The shared `rust-checks` action (Phase 2b) runs most
of them; the rest are steps after it, which run even when one of its checks
failed.

| Check        | Runs in                       | What                                                                                                           |
| ------------ | ----------------------------- | -------------------------------------------------------------------------------------------------------------- |
| formatting   | `linux`                       | `cargo fmt --all -- --check`                                                                                   |
| clippy       | `linux` / `windows` / `macos` | `cargo clippy --workspace --all-targets --locked --all-features -- -D warnings`                                |
| tests        | `linux` / `windows` / `macos` | `cargo nextest run --workspace --locked --all-features --no-fail-fast` + doctests                              |
| pane holders | `linux` / `windows` / `macos` | the e2e tests again with `TMXR_E2E_PANE_HOLDERS=1`                                                             |
| smoke        | `linux` / `windows` / `macos` | build, `tmxr --version`, `--help`, `--completions` for every shell, `--man`; on Windows, PowerShell's pipe too |
| leak guard   | `linux` / `windows` / `macos` | the suite again with a sentinel home (below)                                                                   |
| handoff      | `linux` / `windows` / `macos` | hjkl and nvim hand their edge to tmxr                                                                          |
| access       | `linux` / `windows` / `macos` | the socket (Windows: the pipe) admits only named users                                                         |
| machete      | `linux`                       | unused dependencies                                                                                            |
| deny         | `linux`                       | `cargo deny --all-features check` (licenses, bans, sources, advisories)                                        |
| audit        | `linux`                       | `cargo audit`                                                                                                  |

`fuzz-replay`, `oracle` and `test-conpty` are jobs of their own. The last is the
Windows suite on the bundled ConPTY: its files stay in `target/`, where every
later run would use them, so it cannot share a job with the built-in ConPTY's.

The leak guard (after hrdr's) runs the suite again with `$HOME` and the XDG
roots aimed at an empty sentinel directory, and fails if a test wrote to tmxr's
places there or to tmxr's directories under the real home (Windows finds the
home folder through the shell, not `$HOME`). Every e2e test still sets
`TMXR_TMPDIR` and the XDG roots to its own temp directory; the guard is what
catches one that does not. The handoff and access steps come after it, because
they change the machine (programs on `PATH`, a second user, a server with the
real home).

Conventions carried over from hrdr: `RUSTFLAGS=-D warnings`,
`CARGO_TERM_COLOR=always`, `FORCE_JAVASCRIPT_ACTIONS_TO_NODE24`, a concurrency
group cancelling a superseded pull request or branch push run (never a tag or
manual run), `fail-fast: false` matrices, `actions/checkout@v7`, and, in the
jobs not on a shared action (Phase 2b), `actions-rust-lang/setup-rust-toolchain`
with `toolchain: stable` + `rustup update`, `Swatinem/rust-cache@v2` and
`taiki-e/install-action` for nextest.

Also: `.github/workflows/cron.yml` (Monday 06:00 UTC `cargo deny` — the sibling
repos' schedule), `.github/dependabot.yml` (the standard cargo + actions form),
`CODEOWNERS`, the PR template and issue templates from krypt/hjkl,
`.config/nextest.toml` with the `pty-e2e` serial group.

## Phase 2 — first release (M8)

State: v0.1.0 shipped `build`, `publish-github-release` and `tag-release-status`
with the `--completions` / `--man` flags; the crates.io, AUR, Homebrew, Scoop
and Alpine jobs followed after v0.2.3. The app crate is `tmxr-cli` on crates.io
(`tmxr` is taken there); the binary, `.deb` and `.rpm` are still `tmxr`.

- `build` — `x86_64`/`aarch64` `unknown-linux-gnu` (zigbuild, glibc 2.28),
  `x86_64`/`aarch64` `unknown-linux-musl`, `x86_64-pc-windows-msvc` and
  `aarch64-apple-darwin` (11.0); the x86_64 macOS build was dropped after
  v0.20.0, so macOS is Apple silicon only. `.tar.gz` / `.zip` archives with
  their `.sha256`; `.deb` / `.rpm` for the gnu targets.
- `pkg/` templates: `aur/PKGBUILD-bin.in`, `homebrew/tmxr.rb.in`,
  `scoop/tmxr.json.in` (since replaced by the generated output of the shared
  actions, below).
- The binary gains `--completions <shell>` and `--man` (`clap_complete`,
  `clap_complete_nushell`, `clap_mangen`), which every package uses.

## Phase 2b — the shared actions

The checks and the release now call the shared composite actions of
[kryptic-sh/actions](https://github.com/kryptic-sh/actions), pinned by commit
with the release in a trailing `# vX.Y.Z` comment (Dependabot's `github-actions`
ecosystem bumps both), following that repo's migration plan:

- Checks: `rust-checks` sets up the toolchain, the cache and the tools of the
  `linux`, `windows` and `macos` jobs and runs their standard checks; the weekly
  `cron.yml` calls `cargo-deny`. `rust-setup` replaces the toolchain steps of
  the other Linux-only jobs (`fuzz-replay`, `oracle` and the release jobs).
  `build` and `test-conpty` keep `setup-rust-toolchain`.
- Verdicts: `ci-verdict` is `CI result` (every chosen job succeeds, an unchosen
  one may be skipped, `changes` must succeed) and `tag-release status` (every
  job succeeds on a tag, only `alpine`, `aur-bin`, `brew-tap` and `scoop-bucket`
  may be skipped, for a prerelease).
- Release: published on a `v*` ref only (a `workflow_dispatch` from a tag runs
  it only if the tag has no release yet, and from a branch publishes nothing; to
  recover a release, use "Re-run failed jobs"). `preflight`, `build` and
  `install-packages` run on every run but a pull request, so packaging is proved
  before a tag; the jobs after them are the publishing ones. `preflight` checks
  the tag against the workspace version and dry-runs `github-release`. `build`
  needs `preflight` and every check job, and each leg only uploads a workflow
  artifact (archive, `.deb` / `.rpm`, `.sha256` files, plus a `completions-man`
  tarball from the x86_64 gnu leg). `github-release` then downloads them all and
  creates the release with the changelog's notes and every file in one step, so
  every build leg's files go public together (the `.apk` follows from the
  `alpine` job). The order after it: `publish-crates` (`crates-publish`, in
  `environment: release`) and `alpine` (`alpine-apk`, which needs the release to
  exist and generates the APKBUILD, so there is no `pkg/alpine/APKBUILD.in`) in
  parallel, then `aur-bin`, `brew-tap` and `scoop-bucket` (the shared `aur-bin`,
  `brew-tap` and `scoop-bucket` actions) in `environment: release`, only once
  the crates are published and the `.apk` is up or skipped (a prerelease has
  none). A prerelease tag skips all three. The crates come after the release, as
  they did before the migration. The four package actions read the package's
  metadata (description, license, homepage, maintainer, binaries, and the
  completions, man page, AUR dependency and Scoop note in
  `[package.metadata.kryptic]`) from `tmxr-cli`'s `Cargo.toml`, so their jobs
  check the repository out first.
- `ci-result` first checks that its `needs` and `ci-scope.py`'s `JOBS` name the
  same jobs, so a check job missing from the script cannot be skipped everywhere
  unseen (the script's self-test does the same for the checks it chooses inside
  each per-OS job); then every job the script chose must succeed and an unchosen
  one may be skipped. The jobs the event chooses rather than the script
  (`preflight`, `build`, `install-packages` and `rehearse-release`) are in its
  `needs` too, outside that comparison but checked to be present, and must
  succeed wherever they run: on every run but a pull request, and
  `rehearse-release` on `main`. The publish jobs stay out of it.
- `rehearse-release` runs on every push to `main` (and a manual run from it):
  `github-release`, `crates-publish` and `alpine-apk` in dry-run mode (the last
  from a stand-in tarball), so a packaging or changelog problem shows before a
  tag. Once the current version's release exists, `aur-bin`, `brew-tap` and
  `scoop-bucket` dry-run against it too; the bump commit's run, before its tag,
  skips them.

The publishable crates are the workspace's own, in dependency order from
`cargo metadata`: a new library crate needs no list edited.

Before the first tag of a new repo:

- The `release` environment must exist, restricted to `v*` tags (a deployment
  tag policy); `publish-crates`, `aur-bin`, `brew-tap` and `scoop-bucket` run in
  it. It holds no secrets yet, so those jobs fall back to the repo and org
  secrets; the owner moves `CARGO_REGISTRY_TOKEN`, `AUR_SSH_KEY`, `BREW_SSH_KEY`
  and `SCOOP_SSH_KEY` into it.
- tmxr must be added to the allowlists of the org secrets `AUR_SSH_KEY`,
  `BREW_SSH_KEY`, `SCOOP_SSH_KEY` (they are scoped to selected repos) and have
  `CARGO_REGISTRY_TOKEN`.
- Check the `tmxr` / `tmxr-*` names are free on crates.io and the AUR.
- Site entry on kryptic-sh.github.io (`content/tmxr.html`, `build.py`
  `SIBLINGS`, `pages.yml` sanity loop, the index card, `sitemap.xml`).

## Phase 3 — later

- Property tests (`proptest`, `crates/tmxr-command/tests/props.rs` and
  `crates/tmxr-proto/tests/props.rs`) run with every `cargo test`; a failure
  proptest finds is kept in `props.proptest-regressions` beside the test and
  tried first from then on. Coverage-guided fuzzing is
  [20-fuzzing.md](20-fuzzing.md).
