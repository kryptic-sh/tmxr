# Testing

Every test is shown to fail against broken code before it is trusted.

- **Unit tests** in every crate.
- **End to end** (`apps/tmxr/tests/e2e`): the real binary in a pty (ConPTY on
  Windows), keys sent as bytes, its screen parsed with vt1k and polled. The
  nextest config runs them serially.
- **The tmux oracle** (`tmxr-compat-oracle`): the same input to tmux and tmxr,
  compared, with intended differences listed in `corpus/known_divergences.toml`.
  A check is re-read until both agree, so it must have no side effects
  (`new-window -P` would run twice); commands that create things are tested end
  to end instead.
- **Handoffs** from hjkl and nvim, and the socket's or pipe's refusal of another
  local user, in CI.

## Habits the suite depends on

- The harness sets `assume-paste-time = 0`, as tests type whole key sequences in
  one write, and `default-command`, so panes do not run a login shell.
- Type into a new pane only after its prompt: a Windows ConPTY can hold an Enter
  typed before the shell's first read.
- Windows' console host merges mouse moves in a row (drags too) that its reader
  has not taken yet into the last one, unless the reader has VT input on, which
  the oracle's client does not: a case that checks each move waits for it to
  show before sending the next.
- Load decides most one-off failures: with other programs busy the e2e suite
  fails several tests in a run, idle none.

## Fuzzing

`fuzz/` is a cargo-fuzz crate outside the workspace, with one function per
target in `src/lib.rs`, committed seeds, and every crash kept as a minimized
input under `regressions/`, which `tests/replay.rs` runs on stable in CI.
`.github/workflows/fuzz.yml` runs every target briefly on each push to `main`
and longer nightly. vt1k and ttyr are fuzzed in their own repositories too.

- A target checks an invariant where it can (round trip, chunking, bounds, clean
  refusal), not only for panics, and is shown to find a planted bug first.
  `resurrect` could not be shown so: its only parser is serde's derive.
- Short runs find only shallow faults: a panic planted on a two-byte input was
  not reached in a minute by `proto_frame`, `config_toml` or `splitters`.
- Not fuzzed: anything that starts processes, and the server loop as a whole,
  whose parsers are fuzzed one by one.
- The fuzz crate does not build on Windows (libfuzzer provides `main` only where
  supported), so replay is Linux only.
