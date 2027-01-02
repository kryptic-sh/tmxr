# Refactor: file sizes, seams, names and Rust idiom

## Status

Planned, 2026-12-23, asked for by the owner. Slice 1, the fix for a crash that
the default options reach, is done and shipped in 0.21.1. The owner said on
2027-01-02 to go ahead: slices 2 to 13 come first. The rest waits until phase 7
ends, with a stop for the owner after each phase (see [Slices](#slices)).

The rules are the organisation block of `AGENTS.md` and its "This project"
section, which wins where they differ.

## Survey

Sizes are production / test lines at `68d75f2`. Inline `#[cfg(test)]` modules
and test files count as tests. Five Rust files are past the limits and seven
more are over 1,000, as is `ci.yml`. No test file is over 3,000.

New modules are children of the file unless the path says otherwise. `server/`
paths are under `crates/tmxr-server/src/server/`.

| File                                   | Prod / tests | Verdict                                                                                             |
| -------------------------------------- | ------------ | --------------------------------------------------------------------------------------------------- |
| `crates/tmxr-server/src/server/mod.rs` | 1,937 / 103  | `buffers`, `clipboard`, `timers`, `dispatch`, `message_log`, `frames`, `listener`, `config_overlay` |
| `crates/tmxr-server/src/render.rs`     | 1,813 / 395  | `theme.rs` at the crate root, `status`, `pane`, `picker`, `clock`, and `borders` after cut 41       |
| `crates/tmxr-command/src/format.rs`    | 1,742 / 533  | `time`, `expression`, `modifiers`, `matching`, `style`. Colour items to the crate's `colour.rs`     |
| `crates/tmxr-server/src/pane_io.rs`    | 1,636 / 615  | `queue`, `holder_client`, `replay`, `launch`, `exe`                                                 |
| `crates/tmxr-server/src/copy/mod.rs`   | 1,518 / 0    | `motion`, `selection`, `apply`                                                                      |
| `apps/tmxr/src/holder.rs`              | 1,455 / 165  | `queue`, `flow`, `pipe`, `conn`, `program`, `startup_query`                                         |
| `crates/tmxr-config/src/lib.rs`        | 1,416 / 454  | `values`, `theme`, `file` (the serde mirror), `load`                                                |
| `crates/tmxr-server/src/vars.rs`       | 1,267 / 30   | `loops`, `mouse`, `hooks`. The name table `get` stays whole                                         |
| `server/panes.rs`                      | 1,263 / 0    | `server/spawn`, `server/split`, `server/queries`, `server/pty_events`                               |
| `crates/tmxr-term/src/emulator.rs`     | 1,215 / 952  | `hooks` (the `vt1k::Callbacks`), `history`                                                          |
| `crates/tmxr-server/src/state_file.rs` | 1,212 / 317  | `format`, `files`, `capture`, `adopt`. The saved types stay                                         |
| `crates/tmxr-server/src/cmds/pane.rs`  | 1,003 / 0    | `cmds/capture`, `cmds/send_keys`                                                                    |
| `server/input.rs`                      | 933 / 175    | Keys, plus three other jobs: `server/completions`, `server/typing`, `server/sizing`                 |
| `server/attach.rs`                     | 602 / 0      | Attaching, plus sizing sessions: `server/sizing`                                                    |
| `crates/tmxr-server/src/layout.rs`     | 893 / 329    | Geometry, plus layout strings and presets: `custom` (tmux's name for the strings), `presets`        |
| `crates/tmxr-server/src/hooks.rs`      | 891 / 591    | Hooks, plus monitor hooks: `monitor`                                                                |
| `cmds/prompt.rs`                       | 877 / 0      | Prompts, popups and menus, shell commands, choosers: `cmds/popup`, `cmds/shell`, `cmds/choose`      |
| `overlay/prompt.rs`                    | 876 / 48     | Line editor, plus Tab completion: `completion`                                                      |
| `overlay/mod.rs`                       | 768 / 308    | Overlay state, plus the picker constructors: `choosers`                                             |
| `crates/tmxr-server/src/util.rs`       | 243 / 111    | A `util` module with several owners. Gone: `host`, `argv`, `pattern`, `foreground`, own base64      |
| `.github/workflows/ci.yml`             | 1,317 lines  | Checks, plus the release. Left alone                                                                |

In the table, `server/sizing`, `server/completions`, `server/typing` and
`server/foreground` are new files under `server/`. `host`, `argv` and `pattern`
are new files at the server crate's root.

Read: the production code of every file over 500 lines, with comments and inline
test modules left out, plus `ci.yml`. The data rows of the option table and the
key name table were filtered out, and `x11_colours.rs` was only glanced at. The
smaller files were skimmed (module docs and item names), apart from
`process.rs`, `encode.rs`, the client's `lib.rs` and `util.rs`. Test files were
not read. Outside the table, nothing was found to split.

Where the parts of the two largest seams live:

- `server/mod.rs`: `send`, `send_last`, `handle_control`, the client messages
  and command completion go to `dispatch`. `log_message` and `show_message*` go
  to `message_log`. `render_all`, `mark_*_dirty`, `mark_window_output` and
  `forward_passthrough` go to `frames`. `spawn_accept` and `rebind` go to
  `listener`. `marked_pane` and `window_is_marked` stay with `Server`.
- `render.rs`: `ThemeColours`, `resolve_colour` and the style application go to
  the root `theme.rs`, so that `format_draw` no longer imports `render`, which
  imports it. `draw_runs`, `draw_runs_themed`, `runs_width` and
  `draw_box_themed` stay in `render.rs`. `draw_preview` goes to `picker`.
  `draw_window` mixes panes, borders and status lines, so `borders` moves only
  once it is cut.

## Long functions

Cut these at their steps. Lengths are whole functions, in lines. The slice
numbers refer to "Slices".

| Slice | Function                | File               | Lines | Cut at                                                                             |
| ----- | ----------------------- | ------------------ | ----- | ---------------------------------------------------------------------------------- |
| 32    | `run`                   | `cmds/pane.rs`     | 725   | One function per arm; `select-pane` is three                                       |
| 34    | `run`                   | `cmds/prompt.rs`   | 600   | One function per arm                                                               |
| 37    | `run`                   | `cmds/window.rs`   | 389   | One function per arm                                                               |
| 38    | `run`                   | `cmds/session.rs`  | 371   | One function per arm                                                               |
| 39    | `CopyMode::apply`       | `copy/mod.rs`      | 314   | Movement, scrolling, selection, jumps and marks; search to `copy/search.rs`        |
| 40    | `adopt_state`           | `state_file.rs`    | 299   | Server counters and options, sessions, windows, panes, consumed files              |
| 41    | `draw_window`           | `render.rs`        | 248   | Resolve styles, draw panes, border cells, pane status lines, fill outside          |
| 43    | `session`               | client `lib.rs`    | 227   | Handshake, then one function per `ServerMsg`                                       |
| 44    | `run_command`           | `copy/commands.rs` | 200   | `refresh-from-pane`, then the copy, pipe and search groups                         |
| 45    | `ServerState::validate` | `state_file.rs`    | 190   | Sessions, windows, panes, groups, layouts                                          |
| 46    | `client_key`            | `server/input.rs`  | 172   | Activity and overlay, assumed paste, prefix and table lookup, copy and clock modes |
| 47    | `pty_event`             | `server/panes.rs`  | 171   | One function per event                                                             |
| 48    | `run`                   | `cmds/buffer.rs`   | 171   | One function per arm                                                               |
| 49    | `queue_changes`         | `notify.rs`        | 160   | Sessions, windows, panes, firing, clients                                          |
| 50    | `run_pending_hooks`     | `hooks.rs`         | 155   | Resolve the scope, fill the arguments, count the firing, run                       |

In `apply`, the `goto-line` arm returns early, past the cursor clamp at the end.
Keep that.

Not cut: `Vars::get` and `From<File> for Config` are name tables. The fuzz
`holder_session` is one driver's dispatch. `Server::handle` and the other
functions of 100 to 160 lines are looked at again when their file has been
split: `unhandled_csi`, `capture_state`, `target::pane`, `set_option`, the
options `run`, `format_draw::runs`, `mouse::handle`, `tick`, `render_all`,
`pipe::open`, `HolderPipe::open`, `item_value`, `restore_session`,
`start_io_threads`, `draw_picker`, `draw_pane`, `draw_overlay` and `split_pane`.

## Names

tmux's command, option, key and format names stay, as do kebab-case config keys.
No config key, command, flag or `TMXR_*` variable changes, so no end user has
anything to edit.

| Old                                                                 | New                                                                                | Kind         | Who sees it               |
| ------------------------------------------------------------------- | ---------------------------------------------------------------------------------- | ------------ | ------------------------- |
| `TMUX_BIN`                                                          | `TMXR_ORACLE_TMUX_BIN`                                                             | environment  | contributors, CI          |
| `ORACLE_PANE`                                                       | `TMXR_ORACLE_PANE`                                                                 | environment  | contributors              |
| `ORACLE_REQUIRE_TMUX`                                               | `TMXR_ORACLE_REQUIRE_TMUX`                                                         | environment  | contributors, CI          |
| `TMUX_VERSION`, `HJKL_VERSION`, `TAG`, `REPOSITORY`, `NEEDS`, `RUN` | each with `TMXR_` in front                                                         | workflow env | nobody outside CI         |
| `SMOKE_SECONDS`, `LONG_SECONDS`, `SECONDS_TO_RUN`, `TARGET`         | each with `TMXR_` in front                                                         | workflow env | nobody outside CI         |
| `SENT_KEY_DEPTH_LIMIT`, `SOURCE_DEPTH_LIMIT`, `SCAN_LIMIT`          | `MAX_SENT_KEY_DEPTH`, `MAX_SOURCE_DEPTH`, `MAX_SCANNED_FD`                         | constant     | no                        |
| `COMPILED_LIMIT`, `KITTY_STACK_LIMIT`                               | `COMPILED_CAPACITY`, `KITTY_STACK_CAPACITY`                                        | constant     | no                        |
| `QUEUE_LIMIT`, `BUF_LIMIT`                                          | `QUEUE_MAX_BYTES`, `PASSWD_BUF_MAX_BYTES`                                          | constant     | library users (the first) |
| `STEP_LIMIT`, `FLUSH_LIMIT` (two), `CLOSE_FLUSH_LIMIT`              | `STEP_TIMEOUT`, `FLUSH_TIMEOUT`, `CLOSE_FLUSH_TIMEOUT`                             | constant     | no                        |
| `CONNECT_RETRY`, `ACCEPT_RETRY`                                     | `CONNECT_RETRY_DELAY`, `ACCEPT_RETRY_DELAY`                                        | constant     | no                        |
| `MAX_FRAME`, `MAX_HOLDER_FRAME`, `MAX_CONTROL_REASON`               | `FRAME_MAX_BYTES`, `HOLDER_FRAME_MAX_BYTES`, `CONTROL_REASON_MAX_BYTES`            | constant     | library users             |
| `MAX_STATE_BYTES`, `STDIN_PIECE`, `REPLAY_PIECE`                    | `STATE_MAX_BYTES`, `STDIN_PIECE_BYTES`, `REPLAY_PIECE_BYTES`                       | constant     | library users             |
| `MAX_DCS`, `MAX_SEQUENCE`, `MAX_PALETTE_OSC`, `MAX_OUTPUT`          | `DCS_MAX_BYTES`, `SEQUENCE_MAX_BYTES`, `PALETTE_OSC_MAX_BYTES`, `OUTPUT_MAX_BYTES` | constant     | no                        |
| `FLOW_WINDOW`, `SERVER_STACK`                                       | `FLOW_WINDOW_BYTES`, `SERVER_STACK_BYTES`                                          | constant     | no                        |
| `HOLDER_WRITE_BYTES`, `CONN_QUEUE_BYTES`                            | `HOLDER_WRITE_MAX_BYTES`, `CONN_QUEUE_MAX_BYTES`                                   | constant     | no                        |
| `HOLDER_WRITE_QUEUE`, `CONN_QUEUE`, `CLIENT_QUEUE`                  | `HOLDER_WRITE_CAPACITY`, `CONN_QUEUE_CAPACITY`, `CLIENT_QUEUE_CAPACITY`            | constant     | no                        |
| `PIPE_QUEUE_CHUNKS`, `QUEUE_CHUNKS`                                 | `PIPE_QUEUE_CAPACITY`, `QUEUE_CAPACITY`                                            | constant     | no                        |
| `SEARCH_MAX_LINE`                                                   | `SEARCH_MAX_COLS`                                                                  | constant     | no                        |
| `HookFormat::get_var`                                               | `var`                                                                              | method       | no                        |
| `quoting_rules`, `word_motions`, `legacy_table`, `mouse_encodings`  | a sentence each, worded from what the test asserts                                 | test         | no                        |

An old variable left set is silently ignored. That is a trap for the oracle. If
`ci.yml` still exports `ORACLE_REQUIRE_TMUX` after the code stops reading it, a
missing tmux skips the comparison and the job passes. A stale `TMUX_BIN` makes
the oracle use whatever `tmux` is on `PATH`. The three names change in one
commit with `ci.yml` and `README.md`. A workflow variable missed in a `run`
script expands to nothing without an error, so the old names are searched for
after.

Kept: `WINDOW_MAXIMUM` is tmux's own name. `get_cursor_position` is ratatui's
`Backend` method. `RUSTFLAGS`, `CARGO_*`, `GH_TOKEN` and the other variables
tools read are theirs. A library user of a renamed public constant gets a
compile error. Only test names under three words were checked.

## Rust idiom

- **`allow` without a reason.** 15 sites
  (`git grep -nE '#!?\[(cfg_attr\([^]]*)?allow\(' -- '*.rs'`). 12 are
  `clippy::too_many_arguments`, mostly the pane and window spawn paths. Pass a
  struct. 3 are `cfg_attr(not(test), allow(dead_code))` in `format_draw.rs`,
  `menu.rs` and `render.rs`: make the helper `#[cfg(test)]` or give a reason.
- **Several `bool`s.** 13 signatures, found by reading them (a one-line grep
  misses the wrapped ones): `split`, `split_pane`, `insert_leaf`, `join_pane`,
  `push_zoom`, `apply_modes_record`, `show_message_for`, `CopyMode::page`,
  `page_lines`, `jump_to_prompt`, the copy search `find`, `flags` in `model.rs`
  and `overlay/prompt.rs`'s `completion`.
- **IDs are aliases.** `SessionId`, `WindowId`, `PaneId` and `ClientId` are
  `u32` (`model.rs`), and `UserId` is `String` (`access.rs`). Each becomes a
  newtype. postcard and serde_json write a newtype struct as its inner value, so
  no format changes. `hjkl-layout` names its leaves with its own `usize`
  `WindowId`, so the conversion lives at that boundary.
- **Strings for a set of values.** `extended_keys`, `extended_keys_format`,
  `set_clipboard` and `rgb_colour` in `Config` become enums with the same
  spellings, in the `choice!` macro of `table.rs`. A wrong value is then
  refused: today `set-option` copies `set-clipboard` and `extended-keys` as
  given and the config file checks none of the four, so a wrong `set-clipboard`
  acts as `external` and a wrong `extended-keys` as `off`, where tmux answers
  `unknown value`. `ExtendedKeys` and `ExtendedKeysFormat` already exist in
  `tmxr-term`: the one definition moves to `tmxr-command`, which `tmxr-config`
  and `tmxr-term` both depend on, and `tmxr-term` re-exports it. `socket_access`
  stays: the server refuses to start on a wrong one, and the loader would
  instead leave it out and start.
- **Home-made standard traits.** 22 `fn parse(&str)`, counted by
  `git grep -hE 'fn parse\((s|value|v|spec|name): &str\) -> (Option|Result)<Self' -- 'crates/*.rs'`.
  Also `ExtendedKeys::from_option`, `ExtendedKeysFormat::from_option` and 20
  `fn as_str(self)`. They become `FromStr`, `From<&str>` and `Display`.
- **Clones to satisfy the borrow checker.** 7 `inherited = srv.…clone()` or
  `.into_owned()` in `cmds/scoped.rs` and `cmds/session.rs`. Borrow the fields
  apart.
- **Errors dropped.** `restore_own_session_options` and `restore_own_options` in
  `state_file.rs` discard `set` failures, so a saved option vanishes without a
  word. Log it. 128 `let _ =` outside `write!` are in production code, most with
  no comment. `pane_io.rs`, the holder and `state_file.rs` have the most: give a
  reason where it is not obvious, and handle what should not be dropped.
- **Duplicates.** `HOLDER_ARG` (`pane_io.rs`, the holder), `REPLAY_PIECE` (the
  holder, `holder_state.rs`), `fnv1a_64` (`socket.rs`, `state_file.rs`; output
  must not change), `spawn_detached` with `quote_arg` (`tmxr-client`'s
  `spawn.rs`, `pane_io.rs`; the [pane-holders default](pane-holders-default.md)
  plan meant them to be shared) and the basename helpers
  `resurrect::program_name` and `util::process_name`. The last two differ: only
  one strips a leading `-`, and they treat a bare `.exe` apart. Pin both
  behaviours before merging. `strip_prefix_ignore_case` (`colour.rs`) and
  `strip_prefix_any_case` (`keys/names.rs`) are the same function.
- **Repeated code.** The hook arms of `Vars::get` all call `get_var` with their
  own name: one arm. `Pane { … }` is built in `spawn_pane`, the split failure
  path and `adopt_state`: a `Pane::new`.
- **Lints.** `fuzz/Cargo.toml` is its own workspace and has no `[lints]`. Give
  it the shared set.
- **Module files.** Five `mod.rs` (`terminal`, `cmds`, `copy`, `overlay`,
  `server`) beside `x.rs` + `x/` elsewhere. Rename to `x.rs`.

## Slices

One commit each, except slice 31, which has two; one coder and one review each.
One fix and the `vt1k` upgrade come first, then what phase 7 of the
[pane-holders default](pane-holders-default.md) plan would otherwise collide
with. The rest waits until phase 7 ends: the commit that turns `pane-holders` on
by default is on `main`, or the owner decides to leave it off. It runs in three
phases, moves, cuts and the rest, with a stop for the owner after each.

A **move proof** is: the removed lines equal the added lines apart from `use`,
`mod`, `impl` headers, visibility and module docs; `cargo nextest list` shows
the same tests, differing only in module path; the old paths still resolve by
re-export; no new rustdoc link warning for the crate. Tests move with what they
test. Private items get `pub(super)`, not `pub(crate)`, where that is enough.

### Fixes first

2. **Copy mode keeps its own links.** `CopyMode::lines` holds bare numbers that
   `render.rs`, `mouse_hyperlink` and `copy_cursor_hyperlink` look up in the
   pane's live table, so `copy-mode -s` and view mode, whose lines come from
   another screen, look them up in the wrong one today: a test of each is seen
   to fail first. Copy the links in when the lines are taken, into a map keyed
   by number. `add_to_view` replaces `cm.lines` in place, so it refreshes them
   too. It must land before slice 3.
3. **Upgrade to `vt1k` 0.3.0**, which reuses link numbers and which
   `vt1k = "0.2.2"` does not accept. Not between phase 7's two builds, and not
   beside slice 23. Change the root and `fuzz/` manifests and both lockfiles.
   `golden.snapshot`, the `snapshot_load` seeds (`snapshot_seeds`) and the
   headers of its regression inputs name the version, so write them again, each
   regression still refused for its own reason. A snapshot from a server on
   0.2.2 is then refused, and its pane replays from the holder's ring: say so in
   the changelog.

### Before phase 7 of pane-holders-default

4. Pin the state file: a golden digest of `encode_state_bytes` for a fully
   filled `ServerState`, with both `SavedOptionValue` variants, shown to fail
   when two fields are swapped. Today only round trips and fuzz seeds cover it,
   and a round trip passes a reorder. Pin every option value's `show()` spelling
   too: the file stores that text, and a restore drops a spelling it cannot read
   without a word.
5. Move `pane_io.rs` (survey table). `apply_modes_record` and
   `replay_into_emulator` keep their paths, which `fuzz/` imports.
6. Move `apps/tmxr/src/holder.rs`. `Holder` stays; `conn` and `program` take
   `impl` blocks.
7. Move `state_file.rs` (after 4). Serialized types do not move. Slice 4's tests
   and the fuzz replay stay green.
8. A spawn description for the `too_many_arguments` of `pane_io` and `conn`.
9. The dropped errors of `pane_io`: a reason where it is not obvious, handling
   where one should not be dropped.
10. The same for the holder.
11. The same for `state_file.rs`, the two option restore errors logged among
    them.
12. `HOLDER_ARG`, `REPLAY_PIECE` and one `fnv1a_64` into `tmxr-proto`. The hash
    is tested against the FNV-1a reference values: its output must not change.
    `REPLAY_PIECE` becomes public here, so slice 53 renames it.
13. One `spawn_detached` and `quote_arg` in `tmxr-term`, which both sides
    already depend on. Compare the two copies first. Keep the Windows quoting
    tests.

Then phase 7 of the pane-holders-default plan. Nothing below starts until the
commit that turns `pane-holders` on by default is on `main`, or the owner
decides to leave it off.

### Phase 1: moves

14. Doc comments that sit on the wrong item: `CaptureFlags`, `PaneStyles`,
    `iso_week`, `spawn_accept`, `next_session_id` and `session_of_pane` each
    carry another item's. Comments only.
15. Rename the five `mod.rs` to `x.rs`. Proof: `git diff -M` shows pure renames.
    Then correct the paths that name them in `docs/`.

Slices 16 to 31 each take one source file, to the modules in the survey table.

16. `server/mod.rs`. `Server`, its types and the run loop stay.
17. `render.rs`, all but `borders`.
18. `tmxr-command`'s `format.rs`. Public items are re-exported.
19. `copy/mod.rs`.
20. `tmxr-config`'s `lib.rs`. The serde mirror moves whole, so no key changes.
    `DEFAULTS` is `include_str!("../defaults.toml")`, relative to its own file:
    keep it in a file directly under `src/`.
21. `vars.rs`. `get` and `NAMES` stay, so `names_lists_every_variable_in_order`
    still reads them.
22. `server/panes.rs`.
23. `emulator.rs`, either after `vt1k`'s `park/alt-screen-fixes` has landed with
    the change it brings to `Emulator::snapshot`, or before it starts.
    `snapshot.rs` reads `Hooks` and `Emulator` fields, so their visibility
    widens to `emulator` and no further. `golden.snapshot` stays green.
24. `cmds/pane.rs`: `CaptureFlags`, `capture` and the SGR writers to
    `cmds/capture`.
25. `server/attach.rs`: sizing to `server/sizing`.
26. `server/input.rs` (after 25): completions, typing into panes, and the latest
    client into `server/sizing`.
27. `layout.rs`. Layout strings are what the state file and resurrect save:
    their output must not change.
28. `hooks.rs`: monitor hooks.
29. `overlay/mod.rs`: the picker constructors.
30. `overlay/prompt.rs`: completion.
31. `util.rs`, which is then deleted. Two commits.

    First the swap to the `base64` crate, with no `base64` module of ours:
    - The crate is in `Cargo.lock` already (0.22.1, through `termwiz`). It
      becomes a direct dependency of `tmxr-server`.
    - `tmxr-cli`'s one call, in the e2e `panes.rs`, is under `#[cfg(windows)]`.
      Its dev-dependency goes under `[target."cfg(windows)".dev-dependencies]`.
    - Both lockfiles change, the root's and `fuzz/`'s, as in slice 3.
    - Today's decoder accepts non-zero trailing bits (`Zh==`). The crate's
      `STANDARD` engine refuses them, so configure the engine to keep that.
    - A move proof cannot show a swap. The RFC 4648 tests, bad inputs included,
      do, with a new one that `Zh==` decodes. See it pass on the old code first,
      then on the crate with the same inputs and results.

    Then the moves. The configured engine and the base64 tests go to
    `server/clipboard`, where slice 16 put their callers. Old paths need no
    re-export: update the callers.

### Phase 2: cuts

One function per commit. A cut changes no behaviour and is proven by the
existing tests of its command or path. Where none reaches a branch, write the
test first and see it pass on the old code. Four moves here need a cut first.

32. `cmds/pane.rs` `run`.
33. Move the `send-keys` and `send-prefix` functions to `cmds/send_keys`.
34. `cmds/prompt.rs` `run`.
35. Move its popup and menu functions to `cmds/popup`, and `run-shell` and
    `if-shell` to `cmds/shell`. Its `client_size` goes with the popups; it is
    not the one in `cmds/mod.rs`, which answers differently.
36. Move `choose-*`, `find-window`, `customize-mode` and `window_matcher` to
    `cmds/choose`.
37. `cmds/window.rs` `run`.
38. `cmds/session.rs` `run`.
39. `CopyMode::apply`.
40. `adopt_state`.
41. `draw_window`.
42. Move the border drawing to `render/borders`.
43. The client's `session`.
44. `run_command`.
45. `ServerState::validate`.
46. `client_key`.
47. `pty_event`.
48. `cmds/buffer.rs` `run`.
49. `queue_changes`.
50. `run_pending_hooks`.

### Phase 3: renames and idiom

51. The three oracle variables, with `ci.yml` and `README.md`. Proof: with
    `TMXR_ORACLE_REQUIRE_TMUX` set and `TMXR_ORACLE_TMUX_BIN` naming no file,
    the oracle fails.
52. The workflow variables, in `ci.yml` and `fuzz.yml`. Proof: a search for the
    old names, then the release rehearsal on `main` and a fuzz run.
53. The public constants, with `Breaking` in the changelog: every crate but the
    oracle is published.
54. The private constants.
55. `get_var` to `var`, and the four test names.
56. A split description type for `split`, `split_pane`, `insert_leaf` and
    `join_pane`, replacing their `bool`s and `allow`s.
57. A spawn description for the other `too_many_arguments`, in what were
    `server/panes` and `server/windows`.
58. The three `dead_code` allows.
59. The other `bool` groups: `page`, `page_lines`, `jump_to_prompt`, `find`,
    `push_zoom`, `apply_modes_record`, `show_message_for`, `flags`,
    `completion`.
60. `SessionId` newtype. Slice 4's digest must not change, nor in 61 to 63.
61. `WindowId` newtype.
62. `PaneId` newtype. `SpawnRequest::pane_id` in the holder protocol stays a
    `u32`, converted at that boundary.
63. `ClientId` and `UserId` newtypes.
64. Move `ExtendedKeys` and `ExtendedKeysFormat` to `tmxr-command`, which
    `tmxr-config` and `tmxr-term` both depend on. `tmxr-term` re-exports them. A
    move only.
65. The four option enums. Changelog `Fixed`: a config file with a wrong value
    now reports it, and `set-option` answers `unknown value`. Test each with a
    wrong value through both.
66. `FromStr` and `Display` for the option values of `tmxr-config`. Slice 4's
    spellings stay.
67. `FromStr` and `Display` for the home-made parsers and names of
    `tmxr-command` and `tmxr-server`.
68. The 7 clones.
69. One basename helper.
70. One `strip_prefix` helper ignoring ASCII case.
71. The hook arms of `Vars::get`. rustfmt wraps a long or-pattern over lines,
    which the names test's line regex does not read: change the test with it,
    and see it fail on a missing name.
72. `Pane::new`.
73. `[lints]` for `fuzz/`, with what they find.

### Serialized types and versions

No slice moves `PROTOCOL_VERSION`, `HOLDER_PROTOCOL_VERSION`, `SNAPSHOT_VERSION`
or `STATE_VERSION`. A slice that finds it must is stopped and brought back to
the owner.

| Format          | Slices near it          | Why the bytes hold                                                   | Proven by                                         |
| --------------- | ----------------------- | -------------------------------------------------------------------- | ------------------------------------------------- |
| Wire            | 53, 66, 67              | no `tmxr-proto` message type changes                                 | `wire_format_is_pinned`                           |
| Holder messages | 5, 6, 12, 13, 53, 62    | no message type changes                                              | `GOLDEN_V1` in `holder.rs`                        |
| Snapshot        | 3, 23, 53               | fields are neither reordered nor retyped. Slice 3 changes the header | `golden.snapshot`                                 |
| State file      | 7, 27, 28, 60 to 63, 66 | newtypes encode as before; option spellings stay                     | slice 4's digest and spellings                    |
| Resurrect JSON  | 27, 60 to 63            | no field is renamed                                                  | its tests. A renamed field would be silently lost |

## What breaks silently here

- `.config/nextest.toml` picks its groups by `test(/console_tests/)`,
  `binary(e2e)` and `binary(holder_poc)`. A renamed module or test binary
  matches nothing and the tests run in parallel. No slice renames these.
- Some tests run another test by name with `--exact`: `script_fixture` and
  `console_window_probe` (e2e), and `terminal::guard::tests::panic_fixture`
  (client), which holds its module path. A name that matches nothing runs zero
  tests and exits 0, and only the caller's own assertions notice.
- `names_lists_every_variable_in_order` reads `vars.rs` with `include_str!` and
  finds the first `fn get`. An arm moved to another function or file leaves the
  test failing; the fix is to read every file that holds arms, never to shorten
  `NAMES`.
- `include_str!` paths are relative to the file (slice 20).
- A command name lost in a cut, or a family's `run` missing from the list in
  `cmds::dispatch`, compiles and answers "not implemented". Compare the arm
  names before and after each cut.
- CI runs no `cargo doc`, so a broken intra-doc link after a move is silent.
- postcard encodes by position: a reorder compiles and every round trip passes.
- `fuzz/` has its own lockfile and workspace. `cargo clippy --workspace` at the
  root never compiles it, and it imports `tmxr_server` and `tmxr_term` paths.
- `ci-scope.py`'s self-test names `lib.rs` paths of three crates. No slice moves
  them.
- `docs/backlog/`, the topic docs and the pane-holders-default plan name source
  files and symbols. Each move updates what names what it moved.
- A variable renamed in code but not in a workflow, or the other way round (see
  Names).

## Checks

Per slice: the formatter on the touched files, then clippy and nextest for the
touched crates and the crates that depend on them, and the `fuzz/` clippy and
tests where `fuzz/` imports what moved. The full list of `AGENTS.md` runs on the
final tree before a push.

Only CI proves: the Windows and macOS arms (`pane_io.rs`, the holder,
`process.rs`, `socket.rs`, the client's console code), the bundled ConPTY job,
the pane holder end-to-end run on the three systems, the tmux oracle, the leak
guard, the handoff and access checks, and the release rehearsal. Slices 5, 6, 8
to 10, 13, 16 to 19, 22, 31, 56 and 57 are not done until the three system jobs
are green. The rehearsal warns when a published crate has changed without a
version bump; that is expected between releases.

## Order against other plans and open branches

- **Phase 7 of the [pane-holders default](pane-holders-default.md) plan**
  (measure, then turn `pane-holders` on) works in `pane_io.rs` and the holder.
  Slices 2 and 4 to 13 come before it, so its fixes land in the split files. Its
  two builds must not straddle a slice.
- **`vt1k`**: slice 2, then slice 3 once 0.3.0 is out. `park/alt-screen-fixes`
  changes `Emulator::snapshot`: slice 23 comes before it or after it, not beside
  it.
- **PR 21** (`actions/cache` 5 to 6) edits `fuzz.yml`. Land it before slice 52.
- **[The holder's fuzz target](../backlog/holder-fuzz-model.md)** takes the
  holder's state machine (see Left alone).
- **Backlog, [picker restyle](../backlog/picker-restyle.md)**: `draw_picker`. Do
  slice 17 first.
- The other open pull requests, 26 to 31, are Dependabot's `hjkl-*` 0.48.0
  bumps, to manifests and `Cargo.lock`.

## Left alone

- `x11_colours.rs`, the option table and the key name table: lookup data.
- `mouse.rs`, `process.rs`, `backend.rs`, `target.rs`, `resurrect.rs`, the fuzz
  `lib.rs` and the other files of 500 to 1,000 lines not in the table: one job
  each.
- `Result<_, String>` in the server, client and command code. The messages are
  the text tmux prints, and the crates exist for this app only.
- `SavedPane::holder_endpoint: Option<String>`. serde refuses a path that is not
  UTF-8, so as a `PathBuf` one such holder path would fail the whole state save.
- The Tab completion menu stays, a difference from tmux 3.8.
- `ci.yml` keeps the checks and the release in one file. A `release.yml` would
  need the job dependencies, secrets and the `release` environment threaded
  through, and only a tag proves it.
- The holder's state machine: `HolderSession` is used only by the fuzz target
  `holder_session`, so that target tests a model and not the shipped holder.
  That is [its own backlog item](../backlog/holder-fuzz-model.md).
- `SavedPane::dead: Option<Option<u32>>` beside `empty: bool`. An enum would
  move `STATE_VERSION`, and a new server would then refuse the state an older
  one hands over. Do it with the next change that moves the version anyway.
- `Hello::cwd: String`. A `PathBuf` encodes the same and still cannot carry a
  path that is not UTF-8. Carrying one changes the wire format, so it waits for
  a protocol bump made for another reason.
- `AGENTS.md` in packages: the workspace has no root package, so it is outside
  every one.

## Decisions

Settled as above: `x.rs` is the module file style, `String` errors stay, the Tab
completion menu stays, and `ci.yml` is left whole.

Decided by the owner, 2027-01-02: the refactor goes ahead, and the `base64`
crate replaces the encoder and decoder of `util.rs` (slice 31).
