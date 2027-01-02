# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security

- **The commands, keys, pastes and mouse of a read-only client
  (`server-access -r` users, and `attach -r` clients once attached) now start no
  process, write to no pane or popup and change no other client, nor a session's
  current window, directory or environment, even when another switches it.** A
  command list keeps the rights it started with, so one that runs
  `switch-client -r` stays read-only to its end. Terminal focus, colour and
  theme reports still reach pane programs, and its size still counts unless
  `ignore-size`.
- **What a read-only client does no longer reaches the message log or paste
  detection,** and logged messages hold no control characters.
- **A `server-access` change also applies to a connection still being taken.**
- **A copy to the desktop clipboard takes its display variables only from a
  client that can write,** or from the server's own environment when there is
  none, also when `-t` names a read-only client.
- **A read-only client may not run `show-environment`,** as in tmux.
- **The standard input a client sends for `load-buffer -` or `-I` is limited to
  64 MiB.** Longer input is refused, and the command does not run.
- **A client's `TERM` and tty name are taken only if made of the characters
  terminals' names use,** so `#{client_termname}` and `#{client_tty}` are safe
  in shell commands.

### Breaking

- **`tmxr-server`'s `copy::snapshot` is removed.** A library caller uses
  `copy::snapshot_lines` with the range of every line.

### Fixed

- **Copy mode and view mode show the links of the text they show.** Under
  `copy-mode -s`, in `run-shell` output, and after the pane's program reset its
  terminal, hyperlinks (drawn, and in `#{copy_cursor_hyperlink}` and
  `#{mouse_hyperlink}`) could be missing or wrong. A copy now keeps its links,
  until `clear-history -H` on the pane it was taken from.
- **An alert is logged once in `show-messages`,** also when no client is
  watching its session.
- **Clients attached when the server binds its socket again (SIGUSR1) stay
  attached when others connect.**
- **`switch-client -T` refuses a key table with no binds,** other than `root`
  and the client's default `key-table`.
- **Closing delimiters in formats are found in one read of the text:** those of
  glob classes (`#{m:…}`, `#{C:…}`), of `#[…]` when measuring, and of `#(…)`.
  `#{C:…}` also translates its pattern once rather than for every line of the
  screen. Formats expand to the same text as before.
- **Importing a `tmux.conf` no longer panics on a `set-hook -g` with no hook
  name, or on a `-B` monitor hook with no command.** Both are listed as skipped,
  with why, and `-B spec a b` is no longer imported as a hook named `a`.

## [0.21.3] - 2026-12-30

### Changed

- **Dependencies updated to their latest compatible releases**, among them
  async-trait 0.1.95, bitflags 2.13.3, cc 1.16.0, js-sys 0.3.108 (which pulls in
  tokio 1.55.1), kasuari 0.4.16, line-clipping 0.3.9, proc-macro2 1.0.113,
  signal-hook 0.4.7, siphasher 1.0.6, syn 3.0.12, thiserror and thiserror-impl
  2.0.27, and the wasm-bindgen crates 0.2.131.
- **Previewing a clientless session in `choose-tree` now sizes its windows to
  the viewing client.** When no attached client holds (or, with
  `aggressive-resize`, shows) a highlighted session's window and `window-size`
  is not `manual`, the window resizes to the previewing client's viewport as the
  picker opens or moves, when the viewing client resizes, or when the picker
  closes and leaves a client sizing the session, so the preview renders at full
  size instead of cropped or padded. Sessions with an attached client keep their
  connected client's size.

### Fixed

- **Resurrect now saves and restores session groups.** `SavedSession` records an
  optional `group` name (backwards-compatible with existing saves) and
  `resurrect::apply` rejoins members into their named `SessionGroup` while
  preserving each member's active and last window.
- **Mouse buttons 8 and 9 (`Back` and `Forward`) now reach panes and can be
  bound.** Buttons 8 and 9 are accepted in every button mouse key
  (`MouseDown8Pane`, `MouseDragEnd9Pane`, …), and `encode_mouse` sends xterm
  codes `128` and `129` (with `+ 32` on drag) in SGR and legacy encodings.
- **Drags past a pane's edge or into another pane no longer leak or clamp.**
  With `mouse off`, a drag now tracks the press so motion outside the starting
  pane is dropped instead of sent to another pane; with `mouse on` or `off`,
  forwarded events outside the pane's rectangle are dropped rather than clamped
  to its edge, a `MouseDragEnd` key is located at the release cell rather than
  the press, and legacy one-byte/UTF-8 mouse releases drop modifiers as tmux
  does.
- **Non-kitty panes now receive `CSI E` (`KPBegin`) and `F13`–`F20`, and binds
  on them no longer need kitty keys.** Legacy encoding now emits `CSI E` /
  `CSI 1;mod E` for `KeypadBegin` and xterm's VT220 `CSI 25 ~`, `26`, `28`,
  `29`, `31`–`34` for `F13`–`F20`. `KeypadBegin` and `F13`–`F20` now need only
  the `Legacy` tier, so `list-keys` no longer appends `# needs kitty keys` to
  binds on them.
- **Popups on Windows now send `C-h` and `C-j` in win32-input-mode.** Previously
  `Popup::send_key` wrote raw `0x08` and `0x0a` bytes, which ConPTY misread as
  Ctrl+Backspace and Ctrl+Enter instead of `C-h` and `C-j`.
- **Under `kitty-keys off`, panes no longer answer `CSI ? u`.** A nested tmxr or
  other program probing for the kitty keyboard protocol sees no reply (only DA1
  behind it) and falls back instead of misdetecting the kitty tier while the
  outer server drops its flags.

## [0.21.2] - 2026-12-24

### Security

- **The client now checks the server before it sends anything.** Every release
  up to 0.21.1 is affected: the client did not check who served its socket
  before sending it its environment, directory and command line, and (from
  0.10.0) ran a command the server answered with. It matters where other local
  users or untrusted service accounts share the machine, as with a socket
  directory in `/tmp`, or on a multi-user Windows host. Upgrade; the fix is in
  the client, so running servers need no restart.

  At one of your own label sockets (`-L` or the default, also when named by `-S`
  or `$TMXR`) the client now refuses a socket directory that is a symlink,
  another user's or accessible by others, and a server running as another user
  (on Windows also a pipe another user created), and says which path and why. If
  it refuses a directory of yours, run `chmod 700` on it; if the directory or
  the server is someone else's, set `TMXR_TMPDIR` to a directory only you can
  write to (on Windows, use another `-L` name), and consider what was in your
  environment exposed. A server you name elsewhere, with `-S` or `$TMXR`, may
  still be another user's, so `server-access` users attach as they did, except
  on Windows to the label pipes of a user whose name is theirs followed by `-`
  and more: have that server serve on a `-S` pipe with another name. A command
  to run on detaching is now taken only from a server that has attached the
  client.

  On Windows, a plain client that cannot inspect an elevated server (one in
  another logon session, as the desktop's is to a server started over SSH) now
  refuses it where `socket-access = "users"`: run that client elevated.

  On Linux, `nobody` in a user namespace that does not map every user is now
  refused at its own label sockets: use a `-S` path outside `tmxr-<uid>`.

- **A terminal's answer is no longer typed into the pane.** A long one, such as
  the clipboard's, or one split across reads could reach the active pane as
  keys. Releases up to 0.21.1 are affected. The client now reads its terminal
  with `ttyr` 0.3.2, which drops a string too long to read, and waits 10 ms for
  the rest of a sequence (500 ms while it probes the terminal), so a lone Escape
  reaches the server that much later, with `escape-time` counted from there.
  Upgrade, and detach and attach again.

### Fixed

- **A program's long clipboard copy is no longer lost.** With
  `set-clipboard on`, an OSC 52 copy of more than 765 bytes was dropped without
  a word (or, naming two selections, cut short). Copies are now taken whole, up
  to tmux's default `input-buffer-size` of 1 MiB of encoded data; a longer one
  is dropped. It needs a server started from this version (`tmxr kill-server`
  ends the running one and its sessions).
- **A title cut off before a colour query or change no longer takes the text
  after it** into itself: the colour sequence ends it, as in a terminal. It
  needs a server started from this version (`tmxr kill-server` ends the running
  one and its sessions).

## [0.21.1] - 2026-12-23

### Fixed

- **The server no longer panics on a style item with a non-ASCII character,
  which took every session with it.** Before upgrading, save your work and run
  `tmxr kill-server` (and `tmxr -L <name> kill-server` for each `-L` server): a
  running server keeps the old code. It saves the sessions, and the next `tmxr`
  restores their windows, layout and directories and starts the programs in
  `resurrect.processes` afresh; other programs, scrollback, paste buffers and
  options or key bindings set at run time are lost. With `restore-on-start` off,
  run `tmxr resurrect-restore` after upgrading, before the first `tmxr`.

  If you have already upgraded, save your work and run `tmxr kill-server` now,
  except on Windows coming from 0.18.1 or older: there it ends the old server
  without saving, so first press `prefix C-s` in a client still attached. With
  none attached, the last automatic save (every 15 minutes by default) is what
  comes back.

  Every release from 0.10.0 to 0.21.0 is affected, under the default options:
  text such as `#[aaaaa€]` in a program's name (the window name, through
  `automatic-rename`), a directory's name (the session name, and the path shown
  at `prefix i`) or a pane title (at `prefix i`, or with `pane-border-status` or
  `status 2`) was enough.

- **The client no longer crashes on a long run of Escape bytes from its
  terminal.** Releases 0.5.0 to 0.21.0 are affected (before 0.16.0, on Linux and
  macOS only). The server and sessions survive: run `tmxr attach` again (after
  `reset`, or in a new terminal window, if the terminal is garbled). Alt+Shift+O
  followed at once by four or more digits now arrives as typed, where it could
  be lost or misread. Three or more Escapes arriving at once now read as
  separate Escape keys, except the last two (Alt+Escape, or Alt with the key
  after them); the whole run used to be one Alt key.

## [0.21.0] - 2026-12-23

### Added

- Every tmxr crate on crates.io now carries the MIT `LICENSE` file and lists
  <https://www.kryptic.sh/projects/tmxr/> as its homepage.
- The Alpine package names `mxaddict <mxaddict@kryptic.sh>` as its maintainer;
  it named none before.

### Changed

- `--completions` and `--man` are listed in `tmxr --help` and the man page, and
  refuse any other argument, each other included, instead of silently ignoring
  it. The `.deb`, `.rpm`, AUR, Alpine and Homebrew packages still install the
  man page and the completions for bash, zsh and fish; Scoop only prints how to
  enable PowerShell completions through `$PROFILE`.
- The package description is now "Tmux-style terminal multiplexer for Linux,
  macOS and Windows" on crates.io (`tmxr-cli`), Scoop, Alpine and the `.deb` and
  `.rpm` packages, and that text followed by " (binary release)" on the AUR, all
  read from `Cargo.toml`. `tmxr --help` and the man page give the same text, in
  place of "A tmux-style terminal multiplexer".
- The AUR, Homebrew, Scoop and Alpine packages and the `.deb` and `.rpm`
  packages name <https://www.kryptic.sh/projects/tmxr/> as tmxr's homepage, in
  place of the GitHub repository.
- The AUR package's maintainer changed from
  `kryptic.sh <hello at kryptic dot sh>` to `mxaddict <mxaddict@kryptic.sh>`,
  and the AUR repository's `LICENSE` is now the 0BSD license that Arch puts AUR
  package sources under, in place of a copy of tmxr's MIT license; tmxr itself
  is still MIT.
- The AUR package (`tmxr-bin`) depends on `glibc>=2.28`, the glibc the Linux
  release binaries are built against.

### Removed

- **Intel macOS (`x86_64-apple-darwin`) is no longer built or packaged.** The
  release has no `tmxr-<tag>-x86_64-apple-darwin.tar.gz` archive or its
  `.sha256`, and the Homebrew formula (`kryptic-sh/tap/tmxr`) installs on Apple
  silicon only (`depends_on arch: :arm64`). From this release on, macOS builds
  are Apple silicon only; on an Intel Mac, build from source with
  `cargo install --locked tmxr-cli`.

### Fixed

- **The `.deb` packages depend on `libc6 (>= 2.28)`, the glibc the binary
  needs.** The amd64 package asked for 2.34, so apt refused it on Debian 10 and
  11 and Ubuntu 20.04, and the arm64 package declared no dependency at all.

## [0.20.0] - 2026-12-17

### Added

- **Opt-in pane holders for live server upgrades and crash recovery
  (`pane-holders` and `pane-holder-timeout`).** Added the server options
  `pane-holders` (off by default) and `pane-holder-timeout` (default `0` /
  unset), the versioned `tmxr __holder` wire protocol (`tmxr-proto::holder` with
  golden tests and fuzz targets `holder_frame`, `state_load`, `modes_record`,
  `replay_has_no_effects`, and `holder_session`), per-pane holder endpoints with
  owner peer verification, bounded coalescing output framing (up to 64 KiB) with
  immediate peer hang-up on disconnect or replacement, `pipe-pane` execution
  inside holders so piped commands survive restarts and live upgrades without
  dropping or duplicating bytes, versioned `server.state` persistence on
  structural changes for both graceful restarts and abrupt-crash holder
  adoption, live upwards-only `TMXC` server upgrade handoff and `kill-server`
  control framing, Windows per-version holder cache staging (copying `tmxr.exe`
  and sibling `conpty.dll` / `OpenConsole.exe` so package upgrades are never
  blocked by locked holder binaries), and per-pane `bundled_conpty` passthrough
  reporting.
- **tmux 3.8 hook event arguments, monitor hooks, `wait-for -E/-v`, and
  `#{hook*}` format variables.** Implemented key/value hook event payloads, user
  `@` events (`set-hook -E`), non-inheriting monitor hooks (`set-hook -B/-T` and
  `show-hooks -B/-F`), `wait-for -E/-F/-v/-l/-w`, and all 14 `#{hook*}` format
  variables, matching tmux 3.8a semantics.

### Changed

- **Dependencies updated to their latest compatible releases**, updating
  `toml_edit` to `0.25.22+spec-1.1.0`.

### Fixed

- **Alt-screen switches preserve normal-screen history timestamps across resizes
  and snapshots.** `tmxr-term::Emulator` now keeps normal-screen `history_end`
  timestamps across alternate-screen switches and serializes `history_end` in
  snapshot v2 (while remaining compatible with v1 snapshots from `0.19.0`) so
  lines pulled back from history on resize retain their timestamps.
- **UTF-8 (1005) mouse coordinates are capped to match tmux.** Mouse encoding in
  `tmxr-server` now caps 1005 coordinates at `0x7ff - 0x21`.
- **Popups read `extended-keys` and `extended-keys-format` live.** Popup key
  encoding and output handling now respect runtime changes to `extended-keys`
  and `extended-keys-format`.
- **Windows named pipes use the process token's explicit user SID in their
  DACL.** Replaced Owner Rights (`OW`) in the Windows named-pipe SDDL with the
  explicit user SID so elevated administrators do not grant full pipe access to
  the `Administrators` group.
- **Direct-PTY `pipe-pane` clears `#{pane_pipe}` when the piped child exits.**
  Direct-PTY mode now emits `Event::PipeEnded` once the child exits (after
  joining the `-I` stdout reader so all `PipeInput` bytes arrive first) and
  clears `Pane::pipe`, matching pane-holder mode and tmux 3.8.

## [0.19.0] - 2026-12-16

### Breaking

- **`tmxr-proto` wire protocol bumped from version 15 to 17.**
  `ServerMsg::Mouse` now carries `MouseMode` (`Off`, `Normal`, `Button`, `Any`)
  instead of a `bool`, `TerminalInfo` gained `xpixel` and `ypixel` fields, and
  `ClientMsg::Resize` was added. A 0.19.0 client and server refuse to talk to an
  older peer.

### Added

- **tmux 3.8's 21 new hooks now fire on their events.** Moved all 21 hooks out
  of `hooks::NOT_FIRED` into `hooks::EVENTS` (preserving tmux 3.8's `show-hooks`
  table order) and wired each to fire at its event site: `client-created` /
  `client-closed`, `marked-pane-changed`, `session-added-to-group` /
  `session-removed-from-group`, `pane-activity` / `pane-bell`,
  `pane-shell-prompt` / `pane-command-started` / `pane-command-finished` (via
  OSC 133 `A`/`C`/`D` `ShellMark` tracking in `tmxr-term::Emulator`),
  `pane-created` / `pane-moved` / `pane-resized`, `pane-mode-entered` /
  `pane-mode-exited`, `pane-prompt-opened` / `pane-prompt-closed`,
  `window-created` / `window-closed`, and `window-zoomed` / `window-unzoomed`.
- **tmux 3.8 themes (`themeblack`…`thememagenta`, `theme`, `dark-theme-*`,
  `light-theme-*`) and picker `#[…]` rendering.** Added `Colour::Theme` /
  `ThemeColour` in `tmxr-command` for all ten tmux 3.8 theme colour names, the
  `theme` (`detect`, `terminal`, `light`, `dark`) and `dark-theme-*` /
  `light-theme-*` server options in `tmxr-config` and `tmxr-server` (with
  `#{client_colours}` and `#{pane_floating_flag}`), client-aware theme colour
  resolution in the renderer, inline `#[…]` style rendering in picker rows
  (`draw_picker`), and tmux 3.8's `#{tree_mode_format}` and
  `#{client_mode_format}` (`mode_formats_as_tmux` moved back to `formats.toml`).
- **tmux 3.8 `pane-scrollbars auto-hide` and `pane-scrollbars-timeout`.** Added
  `auto-hide` to `pane-scrollbars` (`off`, `modal`, `on`, `auto-hide`) and the
  window option `pane-scrollbars-timeout` (default `500` ms). Overlay scrollbars
  reveal when scrolling in copy/view mode or hovering over the scrollbar region
  with `mouse on`, and hide automatically after `pane-scrollbars-timeout` ms.
- **Pixel size reporting (`CSI 14 t` / `16 t` / `18 t` and PTY pixel
  dimensions).** `TerminalInfo` and a new `ClientMsg::Resize` message carry the
  outer terminal's pixel dimensions from `TIOCGWINSZ` on Unix; the server
  derives per-cell pixel dimensions, propagates pane pixel sizes into
  `Pty::spawn` and `Pty::resize`, and answers `CSI 14 t`, `16 t`, and `18 t` in
  `tmxr-term` (`Hooks::unhandled_csi`), matching tmux's
  `input_csi_dispatch_winops`.
- **Validated terminal emulator snapshots in `tmxr-term`.** Added
  `Emulator::snapshot`, `Emulator::from_snapshot`, and `Emulator::is_idle` (on
  `vt1k` 0.2.2) with full validation and fuzz coverage (`snapshot_load` and
  `snapshot_roundtrip`).

### Changed

- **`pane-scrollbars modal` draws as an overlay instead of narrowing the pane.**
  Matching tmux 3.8, only `pane-scrollbars on` reserves columns; `modal` (in
  copy/view mode) and `auto-hide` draw over the pane's edge without shrinking
  its content width.
- **A prerelease tag no longer publishes to the AUR, the Homebrew tap or the
  Scoop bucket.** makepkg rejects a hyphenated version, and the stable tap and
  bucket should not hold a prerelease. The GitHub Release and crates.io are
  unchanged.
- **A release's notes are the changelog's section for the tag**, not GitHub's
  generated list of commits. The files are the same as before, with their
  `.sha256` files and the completions and man page tarball.

### Fixed

- **Scrollbar slider drag matches tmux 3.8's row calculation.** Removed the
  legacy `+ 1` offset in `mouse::scroll_to_slider` so dragging a scrollbar
  slider lands on the same scroll position as tmux 3.8.
- **Clicking an item in a keyboard-opened menu closes it as in tmux 3.8.**
  `Menu::mouse` now closes a non-mouse-mode menu on left release and motion
  (matching tmux's `MOUSE_BUTTONS != 0` check) rather than keeping it open.
- **`split-window` whose program cannot start now creates a dead pane instead of
  failing.** Matching tmux, `Server::split` writes the spawn error to a dead
  pane (exit status 1), spends the pane id, honors `remain-on-exit` (keeping the
  pane dead with its `remain-on-exit-format` line when enabled or closing it
  immediately when off), and succeeds.
- **Bound command output is shown in the active pane's view mode.**
  `Server::report` now routes command stdout for an attached client (such as
  `list-keys` or a foreground `run-shell`) into the active pane's view mode via
  `copy::add_to_view`, matching tmux's `cmdq_print`, instead of showing a text
  overlay.
- **View mode stacks over copy mode, resizes with its pane, and refreshes from
  its own screen.** Opening view mode (`copy::add_to_view`) while a pane is
  already in copy mode now saves the copy mode (`Pane::saved_copy`) and restores
  it on leaving; pane resizes (`Server::relayout`) resize `Pane::view` and any
  saved copy mode so subsequent output wraps at the new width; and
  `refresh-from-pane` in view mode snapshots `Pane::view` instead of the
  underlying pane.
- **Popups forward mouse events to their program.** `mouse::capture` now
  includes an open popup's emulator mouse protocol mode under `mouse off`, and
  `mouse::handle` translates events inside the popup's inner content area to
  popup-local coordinates and encodes them to the popup's PTY with both
  `mouse on` and `mouse off`.
- **With `mouse off`, the client enables only the program's requested mouse
  tracking mode.** `ServerMsg::Mouse` now carries `MouseMode` (`Off`, `Normal`,
  `Button`, `Any`) so `Guard::set_mouse` enables only 1000, 1002, or 1003 + 1006
  instead of always turning on 1003, and dropped or ignored mouse events in
  `mouse::handle` no longer update `key_at` (`assume-paste-time`).
- **Long `command-prompt` input scrolls horizontally instead of running off the
  screen edge.** `draw_ask` and `draw_overlay` now keep the prompt prefix
  visible and scroll the input window so the cursor stays on screen, handling
  multi-byte and wide characters cleanly.
- **Toggling `synchronize-panes` while a key is held no longer doubles key
  releases.** `Server::key_reached` now merges newly reached panes into a held
  key's existing `Reached::Panes` list without duplicates, so each pane gets at
  most one release.
- **Held Escape repeats under kitty flag 2 no longer become fresh presses.**
  `Server::escape_time` now holds only `KeyEventKind::Press` for `escape-time`
  and flushes a pending Escape when a repeat arrives, passing Escape repeats
  through as repeats instead of fresh presses.
- **Owner-only `-S` sockets no longer have a pre-`chmod` permission window.** On
  Unix, an explicit `-S` socket outside tmxr's private `0700` directory is now
  bound inside a `0700` sibling temporary directory, `chmod 0600`, and
  hard-linked into place, so it is never visible with wider umask permissions.
- **Failed client thread startup no longer leaves connections open.** The server
  now spawns the writer thread before the reader and hangs up the stream if
  spawning either thread fails, instead of leaving an orphaned reader holding
  the socket open.
- **X11 `cmyk:` / `cmy:` colour parsing is now linear time.**
  `colour::parse_x11` scans floating-point channels in a single pass instead of
  retrying shrinking prefixes quadratically on long inputs.
- **Hyperlink and underline decoration lookup is O(1) and pruned per frame.**
  `backend::Links` now indexes decorations in hash maps and prunes entries no
  longer present on screen after each completed frame, instead of linearly
  scanning an ever-growing table.
- **`--import-tmux-conf` handles escaped trailing backslashes and `%if`
  blocks.** Lines ending in an even number of backslashes (`\\`) are no longer
  joined to the next line, and `%if` / `%elif` / `%else` / `%endif` blocks no
  longer import both branches.
- **Layout parsing rejects zero-dimension and mismatched cells.**
  `layout::parse` now checks that every cell has nonzero width and height and
  that each split's children tile its parent with one-cell borders (matching
  tmux's `layout_check`), instead of accepting malformed layouts that fail to
  round-trip.
- **Nested `{ … }` command blocks no longer re-parse exponentially.**
  `print_block` / `print_command_list` reuse the already-printed inner blocks
  from `tokenize_lines` rather than re-parsing each nested block at every
  enclosing level, and block normalization stops past 64 levels of nesting.
- **Format expansion bounds output size to 128 KiB.** `s///` substitutions,
  `#{R:…}` repeats, loops, `#{e|…}` decimal precision and nested expansions are
  capped so adversarial nested formats (such as nested empty-pattern `s//…/`
  substitutions) cannot multiply output size exponentially.
- **A pane made shorter forgets a shell input mark on a row it took away.**
  Fewer rows take the rows below the cursor first, and the start of the shell's
  input (its OSC 133;B mark) could be on one of them: the mark then pointed past
  the screen, and once the pane grew again at an empty row, so copying the
  command line (tmux-yank's `prefix y`) copied nothing instead of asking the
  shell. Found by the new `snapshot_load` fuzz target.

## [0.18.1] - 2026-12-13

### Fixed

- **The Alpine `.apk` is published again.** v0.18.0's release had no Alpine
  package, because the CI job that builds it failed on abuild 3.18. The job is
  fixed and this release ships the `.apk` alongside the other packages. There
  are no code changes since 0.18.0.

## [0.18.0] - 2026-12-13

### Breaking

- **`rgb-colour` defaults to `auto`, and `auto`'s own rules changed**, so a
  config that sets `rgb-colour auto` explicitly gets different colours too. The
  default was `on`, 24-bit colour for every client; a client on a terminal that
  says nothing of truecolor now gets fewer colours, and `rgb-colour on` is the
  old behaviour. In 0.17.1 `auto` gave 24-bit for a `COLORTERM` of `truecolor`
  or `24bit`, a `TERM` ending `-direct` or any `WT_SESSION`, even an empty one;
  else the 256 for a `TERM` naming 256 colours or none; else the 16. It is now
  capr's rule, shared with the other kryptic-sh tools, and reads, first match
  winning: `NO_COLOR` (not empty), or a `TERM` of `dumb` or a DEC VT (`vt100`,
  `vt220`, `vt100-am` and the like), no colour, where they got colour;
  `COLORTERM` of `truecolor` or `24bit`, a non-empty `WT_SESSION`, a `TERM`
  naming `-direct`, `truecolor`, `24bit`, kitty, alacritty, wezterm, ghostty or
  foot, or a `TERM_PROGRAM` of `iTerm.app`, `WezTerm`, `ghostty` or `vscode`,
  24-bit, so the terminals named now get it and an empty `WT_SESSION` no longer
  does; `TERM=linux`, the Linux console, the 16; a `TERM` naming 256 colours, or
  none, the 256; and the 16 for any other `TERM`. It reads the environment
  alone, not terminfo as tmux does.
- **`tmxr-server`'s `backend::nearest_256` and `backend::nearest_16` are
  removed**: the colour quantisation moved to capr, so a caller uses
  `capr::nearest_256` and `capr::nearest_16` instead.
- **`tmxr-server`'s `backend::ColourDepth` has a new `None` variant** (no
  colour), and the enum is not `#[non_exhaustive]`, so a `match` on it outside
  the crate must handle it.
- **`tmxr-server`'s `Server::apply_rgb_colour` is renamed
  `Server::apply_client_terminals`**, as it now applies each client's glyphs as
  well as its colour depth. A caller updates the call.
- **`tmxr-config`'s `Config` has a `glyphs` field**, the `glyphs` option; a
  caller building one with a struct literal sets it.

### Added

- **`rgb-colour none` sends no colour at all**, for a terminal without colour (a
  serial console, a VT100): every modifier is kept, and as tmux does on such a
  terminal, a cell on a coloured background is drawn reversed, so the status
  line, a selection or a menu still stands out. A reversed cell with a coloured
  foreground is drawn plain, also as tmux, and a bright foreground (SGR 90–97,
  `fg=brightred`) bold.
- **`glyphs` option, `auto`, `unicode` or `ascii`**, for a terminal that cannot
  draw Unicode (a raw TTY, a serial console): a client that cannot is sent ASCII
  of the same width, so no column shifts. Borders become `+`, `-` and `|`,
  blocks `#`, arrows `<`, `>`, `^` and `v`, a wide character `??`, and the
  window title is converted too; pane content, the status line, menus, the
  picker and popups alike, since a program in a pane cannot know the client's
  terminal. `auto` (the default) gives ASCII to a client whose `TERM` is `dumb`,
  `linux` or a DEC VT, or whose locale (`LC_ALL`, `LC_CTYPE`, then `LANG`) is
  `C`, `POSIX` or not UTF-8, and Unicode otherwise, including when it has no
  locale. These rules are capr's too.
- **New public `tmxr-server` API for the colour and glyph settings**:
  `backend::ColourDepth::resolve`, which gives the depth an `rgb-colour` value
  means for a client's environment; `backend::glyph_mode`, which parses a
  `glyphs` value; `backend::AnsiBackend::set_glyphs` and
  `backend::AnsiBackend::plain`, which choose and apply a client's glyph set;
  and `Server::client_glyphs`, which says which set a client gets.

### Changed

- **Dependencies updated to their latest releases**, among the locked ones
  interprocess 2.4.11 and unicode-segmentation 1.14.0.
- **`serde_json` is updated to 1.0.157**, which fixes RUSTSEC-2026-0649,
  RUSTSEC-2026-0650 and RUSTSEC-2026-0659 in 1.0.154, together with `serde`,
  `serde_core` and `serde_derive` 1.0.230 and `pin-project-lite` 0.2.19, which
  replace yanked releases.

## [0.17.1] - 2026-11-28

### Changed

- **Dependencies updated to their latest releases**, among the locked ones cc
  1.12.0 and ahash 0.8.15.
- **An emoji widened by U+FE0F in a pane's last column stays there, one column
  wide, and what follows wraps**, as tmux 3.8 does (vt1k 0.1.1). It moved to the
  next row, which on the pane's bottom row left half a character.

### Fixed

- **A format padded past 10000 columns pads nothing**, as tmux 3.8's
  (`#{p10001:…}` or `#{p-10001:…}`). The width was taken up to a C int, so one
  `display -p '#{p2000000000:}'` made the server allocate gigabytes and could
  bring it down with every session. Found by the new `format_expand` fuzz
  target.
- **Program output split across reads in the middle of a UTF-8 character no
  longer loses the characters after it** (vt1k 0.1.1, working around a bug in
  vte 0.15.0): a character cut at a read boundary, with an invalid byte soon
  after, dropped what followed it, and a C1 control completed that way was
  printed instead of acted on. Found by the new `emulator` fuzz target.
- **A bracketed paste can no longer end itself early.** Paste markers inside the
  pasted text were removed in one pass, so text built to rejoin around a removed
  marker (`ESC [2` + `ESC [201~` + `01~`) became a real end marker, and the rest
  of the paste ran as typed input in the pane. Markers are now removed until
  none is left. Found by the new `encode` fuzz target.

## [0.17.0] - 2026-11-27

### Breaking

- **`tmxr-server`'s `layout::dump` writes tmux 3.8's JSON and takes each pane's
  details** (a new `PaneInfo`: active, place in the last panes, index);
  `model::Window`'s `last_pane` field is now `last_panes`, a list, with a
  `last_pane()` method, `set_active` and `forget_last`. A library caller updates
  the call and field uses.

### Added

- **Windows host names show in lower case**, as other systems' usually are:
  `#H`, `#h`, `#{host}`, `#{host_short}` and a pane's first title. A new server
  option, `windows-proper-hostname` (off by default; `set -s` or the config
  file), shows the name as Windows has it, usually upper case. Other systems
  show the host name as it is either way.
- **The session picker with the mouse**: a click on the session's name in the
  status line opens it (the default `@status_session` marks the name with
  `range=user|sessions`, and the default `MouseDown1Status` opens
  `choose-tree -Zs` on that range, switching as before anywhere else), a click
  on a row in any picker picks that row as `Enter` does, and a click on the
  `[X]` on its top border closes it. While a picker is open the mouse no longer
  reaches the panes under it.

### Changed

- **A drag over a program on the alternate screen copies**, as tmux 3.8's
  default `MouseDrag1Pane` no longer tests `#{alternate_on}`: dragging in `less`
  or `man` (which do not ask for the mouse) selects into copy mode.
- **A hook's `#{command}` is the command that fired it**, as tmux 3.8: in an
  `after-new-window` hook it is `new-window`, not the hook's own command; a hook
  an event fires has the command running when it happened.
- **`show-hooks` lists tmux 3.8's hooks**, in its order: the new ones
  (`pane-created`, `window-zoomed`, `client-created` and the rest, and
  `after-swap-window`) are listed and `set-hook` takes them, so a tmux 3.8
  config that sets one loads; tmxr does not fire them yet. `after-queue`, which
  3.8 dropped, is no longer listed.
- **`#{window_layout}` is tmux 3.8's JSON**: `{"V":2,"L":{…}}`, each cell's
  type, size and offset, and each pane's id, index, and whether it is active or
  how recently it was (`#{window_visible_layout}` too). `select-layout` reads
  the JSON and the older `checksum,cell` string alike, so layouts saved from
  earlier versions still apply; resurrect keeps its own layout record, which is
  unchanged. Each window now remembers every pane it had active, latest first,
  as 3.8 does: when the active pane goes, the one before it takes over.
- **Colour options tmux 3.8 made strings are strings**: `clock-mode-colour`,
  `cursor-colour`, `display-panes-colour` and `display-panes-active-colour` are
  quoted by `show-options` and appended to by `set -a`, as in 3.8.
- **Scrolling in copy mode under vi keys keeps the cursor on its text**, as tmux
  3.8 (issue 5216): `scroll-up` / `scroll-down` move the view and leave the
  cursor on the line it was on, until that line leaves the view; under emacs
  keys the cursor keeps its row on the screen, as before.
- **Copy mode keeps the cursor on the text, as tmux 3.8**: under vi keys the
  cursor goes no further than a line's last character (not a wide one's right
  half; column 0 on an empty line), and `cursor-right` wraps from there; under
  emacs keys no further than just past it. The column remembered for up and
  down, line copies and a rectangle's edge follow, as in 3.8. Rectangle
  selection still goes past the text.
- **The default status lines 2 to 5 are tmux 3.8's**: the pane and session lines
  are indented by `status-left`'s width; each pane's entry is drawn from two new
  window options, `window-pane-status-format` and
  `window-pane-current-status-format` (`#P:[#T]` and the new `#{pane_flags}`:
  `*` active, `-` last, `Z` zoomed), separated by `window-status-separator`,
  which every line now expands; and `pane-status-current-style` and
  `session-status-current-style` default to `underscore`.
- **Copy mode keeps a selection at the bottom, and drops a cleared search's
  count**, as tmux 3.8: `copy-mode -e` (and the wheel's, the slider's and the
  `…-down-and-cancel` scrolls) no longer leaves copy mode at the bottom while a
  selection is made; and once a search's marks are cleared, `#{search_count}`
  and `#{search_count_partial}` are empty rather than the last search's.
- **No paste is guessed from a terminal that brackets pastes**, as in tmux 3.8:
  `assume-paste-time` applies only to a client reading a Windows console's key
  records (conhost), where a paste arrives as keys; everywhere else the client
  turns bracketed paste on, so fast keys run their binds as typed keys.
- **More terminals are asked for extended keys**, as tmux 3.8 asks them: a
  terminal whose XTVERSION names it WezTerm or ghostty, or tmux (by XTVERSION or
  DA2), is sent `CSI > 4 ; 2 m` when `extended-keys` is on. Rio, which 3.8 also
  names, is not.
- **An empty pane has no pid and is not dead**, as in tmux 3.8: for a pane made
  with an empty command, `#{pane_pid}` is empty (it was 0) and `#{pane_dead}` is
  0 (it was 1), so its window is no longer named `[dead]`.
- **Formats follow tmux 3.8's**: `q:` also escapes `{`, `}`, newline and tab, so
  `#{E;q:…}` of text holding a format leaves it unexpanded; `#{loop_last_flag}`
  is set only inside a loop (empty elsewhere, where it was 0); and `#{L:…}`
  loops over attached clients only, not a command client such as the one
  expanding it.
- **`list-keys` prints as tmux 3.8's**: a `bind-key` line has two spaces before
  `-T` when no listed bind repeats; `-N` lists the prefix table before the root,
  puts the prefix key (or `-P`'s text) and a space before every key, pads to the
  widest key listed, and lists noted mouse binds too (tmxr's default mouse binds
  have notes, so `prefix ?` now shows them); `-1` takes the first bind listed,
  not each table's first.

### Fixed

- **`--import-tmux-conf` takes every status option**: `window-status-separator`
  and the window-status styles were left out as unknown; it now finds each
  option's `[status]` key from the same table the config uses.
- **`tmxr kill-server` ends a server from before an upgrade**: a server speaking
  another protocol refused every command, `kill-server` too, though its refusal
  said to run it. The client now ends that server itself, by the process id its
  hello gives: SIGTERM on Unix, which the server takes as `kill-server` and
  saves its sessions; on Windows it is terminated, keeping the sessions' last
  periodic save.

## [0.16.0] - 2026-11-17

### Breaking

- **The client-server protocol is now 15** (once attached the client says what
  its terminal said of its keyboard, the server tells a client whose terminal
  speaks the kitty protocol which flags to ask it for and one in the xterm tier
  to turn modifyOtherKeys on or off, and the client sends its terminal's input
  as `ttyr`'s events rather than crossterm's): after upgrading, a running server
  must be restarted (`tmxr kill-server`); the client says so if it meets one.
- **`tmxr-proto`'s `ClientMsg` has a `Keyboard` variant**, carrying the new
  `KeyboardReport` (`kitty`, `version`, `secondary`, `modify_other_keys`): what
  the attached client's terminal said of its keyboard (whether it answered the
  kitty query, its XTVERSION name, its DA2 type) and whether the client can read
  modifyOtherKeys keys; **`ServerMsg` has an `ExtendedKeys(bool)` variant**.
  **`tmxr-server`'s `server::Attached` has `keyboard_report`, `keyboard` (the
  new `keyboard::Keyboard` tier: `Legacy`, `Xterm`, `Kitty`), `extended_keys`
  and `pending_escape_release` fields**; a library caller building one with a
  struct literal sets them.
- **The library crates take `ttyr`'s key, mouse and input event types in place
  of crossterm's** (`ttyr` 0.3, whose event enums are `#[non_exhaustive]`):
  `tmxr-proto`'s `ClientMsg::Input` carries `ttyr::event::Event`; `tmxr-term`'s
  `encode_key`, `conpty_key` and `encode_mouse` take `ttyr`'s `KeyEvent` and
  `MouseEvent`; `tmxr-command`'s `Key` and `MouseKey::mods` hold `ttyr`'s
  `KeyCode` and `KeyModifiers`, and `Key::from_event` takes `ttyr`'s
  `&KeyEvent`. In `tmxr-server`, `cmds::Ctx::key`, `server::Client::theme`,
  `mouse::MouseTarget::event`, `mouse::Click::mods`, `mouse::handle`,
  `Server::menu_mouse`, `Server::run_bind`, `Server::send_key_to_pane`,
  `Server::terminal_colour`, `menu::Menu::key` and `Menu::mouse`,
  `overlay::Overlay::key`, `popup::Popup::key` and `copy::CopyMode::take_key`
  take or hold `ttyr`'s types. `ttyr`'s `KeyEvent` names its key `key` where
  crossterm's named it `code` (`tmxr-command`'s `Key` keeps `code`), and it is
  not `Copy` (it can carry text), so neither is `copyline::CopyLine`, which
  holds two. A key means what `ttyr` says: the unshifted key with Shift held and
  the shifted character beside it (`a` with Shift and `A` shifted, for Shift+a),
  which `encode_key` and `Key::from_event` read as such; `tmxr-command`'s new
  `Typed` reads one as tmux does, and `Key::to_event` makes one.
- **`tmxr-config`'s `Config` has `kitty_keys` and `terminal_features` fields**,
  the `kitty-keys` and `terminal-features` options, and **`tmxr-server`'s
  `server::Attached` a `keyboard_flags` field**; a library caller building
  either with a struct literal sets it.
- **`tmxr-server`'s `server::Attached` has a `held` field**, the keys its
  terminal pressed into programs and has not released; a library caller building
  one with a struct literal sets it (`Vec::new()`).
- **`tmxr-command`'s `Key` has a `keypad` field**, and its modifiers keep Super,
  Hyper and Meta; a library caller building one with a struct literal sets it
  (`false`), or calls `Key::new`.

### Added

- **tmxr is on crates.io again**: `cargo install --locked tmxr-cli` installs
  this release, and every release publishes the workspace's crates there.
  crates.io's tmxr-cli stopped at 0.9.0 while a crate depended on a crossterm
  fork through git.
- **Key names for every key the kitty protocol reports, in tmux's form, kitty's
  and hjkl's**, wherever a key is bound or named (`bind-key`, `unbind-key`,
  `send-keys -K`, `list-keys`, the `prefix` options, menu and choose-tree keys,
  `command-prompt -k`); plain `send-keys` takes only the names tmux knows and
  types any other word, as tmux does. tmux's names grow `Super-`, `Hyper-` and
  `Meta-` prefixes, F13 to F35, the keypad keys tmux has no name for (`KP=`,
  `KP,`, `KPLeft`, `KPPPage`, `KPBegin`, …) and the lock, media and modifier
  keys (`CapsLock`, `PrintScreen`, `Pause`, `Menu`, `MediaPlay`, `RaiseVolume`,
  `LeftShift`, …); kitty's are read as its docs write them (`ctrl+shift+h`,
  `super+k`, `alt+shift+h`, `kp_enter`, `f13`, `media_play`); hjkl's `<…>` form
  takes neovim's `D-` (Super) and `T-` (Meta) and its key names (`<F13>`,
  `<kEnter>`, `<k0>`). Every spelling of a key is one key, so binding one
  replaces a bind on another; a key prints in tmux's name, else the extended
  one. The keypad's keys are their own (`KP1`, `KPEnter`), and a key table that
  does not bind one falls back to its main key, so a bind on `1` still fires
  from the keypad.
- **`list-keys` marks the binds the client's terminal cannot send**, with a
  trailing `# needs kitty keys` or `# needs extended keys` (C-S-h from a legacy
  terminal, Super from an xterm-tier one), so each line stays a command. Only
  when an attached client runs it itself (from a bind or the command prompt): a
  command client, in a pane or outside tmxr, prints no marks, as tmux prints
  none. Every default bind is sendable from a legacy terminal.

- **Full kitty keyboard protocol support for panes.** A program that pushes
  kitty flags gets keys under every flag the spec has, not only flag 1: under
  flag 2 repeats and releases (`CSI 97;5:3u`), under flag 4 a key's shifted and
  base-layout keys (`CSI 1089:1057:99;6u`), under flag 8 every key as an escape
  code (plain letters, Enter, Tab, Backspace and the modifier keys themselves
  among them), and under flag 16 with 8 the text a key types (`CSI 97;2;65u`).
  `CSI ? u` answers every flag pushed. A key that types text is typed unless
  flag 8 is on, and its release is still reported under flag 2, as kitty's own
  encoder does (which programs are written against), where the spec's prose says
  it has no release. A release goes to the program its press reached, and
  nowhere when the press ran a bind or went to a prompt, menu or mode: a release
  never runs a bind, ends a key table, counts for `escape-time` or
  `assume-paste-time`, nor marks the session active; an Escape held for
  `escape-time` keeps its release, which a program that asked for releases gets
  right after the Escape if it goes alone, and not at all if the Escape makes
  the next key Meta. A program that asked for releases gets one made right after
  each press from a client whose terminal reports none (a legacy or xterm-tier
  terminal), and one for each key still held when the client's terminal stops
  reporting them (focus moving to a program that did not ask for them, a key
  table held, a detach), so no key is left down. Keys from such a client still
  reach a flag-8 pane encoded from what it reported: its typed characters, with
  their shifted key and text, as escape codes. `send-keys` keys have no release.
- **`tmxr-server`'s `kitty::keys_to` and `kitty::KeyTarget`**: the pane or popup
  an attached client's keys go to when they run no bind. **`tmxr-term`'s
  `encode::is_modifier_key`** and the flag constants `KITTY_REPORT_EVENTS`,
  `KITTY_REPORT_ALL_KEYS` and `KITTY_REPORT_TEXT`.
- **Terminals with xterm's modifyOtherKeys get it, as in tmux**: a client whose
  terminal answers XTVERSION as xterm, foot, mintty or iTerm2 (or DA2 as
  mintty), or that `terminal-features` gives `extkeys`, and that does not get
  the kitty keyboard protocol, has its terminal asked for modifyOtherKeys level
  2 (`CSI > 4 ; 2 m`) while `extended-keys` is not `off`, and turned off again
  (`CSI > 4 m`) when it goes `off`, on detach and around `suspend-client` and
  `lock-client`. The keys it then sends (`CSI 27 ; mods ; key ~`) reach binds
  and panes with their modifiers: C-i apart from Tab, M-a without a bare Escape,
  and Ctrl+h with Caps Lock on (`CSI 27;5;72~`, the upper-case letter) as C-h,
  where tmux reads it as C-H. A terminal with both protocols gets kitty's,
  unless `kitty-keys` is `off`. Unlike tmux, `extended-keys` and
  `terminal-features` take effect on attached clients at once. A Windows client
  outside Windows Terminal, which reads console key records, tells the server it
  cannot read these keys and is never asked.
- **The `terminal-features` server option**, tmux's: an array of
  `pattern:feature:feature` entries giving a client whose `TERM` matches the
  pattern those terminal features, set and shown as tmux's (a whole value splits
  at commas, `-a` adds to it, `name[index]` sets or with `-u` removes an item),
  with tmux's default. tmxr acts on `extkeys` alone and reads tmux's other
  feature names; `--import-tmux-conf` takes `set -as terminal-features ',…'`.
- **`tmxr-server`'s `keyboard` and `features` modules**: each attached client's
  keyboard tier (`keyboard::tier`, `keyboard::extended_keys`) and tmux's
  `extkeys` by name or `terminal-features` (`features::extkeys`).
  **`tmxr-config`'s `Array::assign_split`** and `TERMINAL_FEATURES_SEPARATORS`.
- **`tmxr-server`'s `kitty::speaks`**: whether an attached client said its
  terminal speaks the kitty keyboard protocol.
- **`tmxr-client`'s `PROBE_WAIT`**: how long the attaching client waits for its
  terminal's answers to what it asks it, for tests timing an attach.
- **The `kitty-keys` server option**, tmxr's own: `on` (the default) or `off`.
  `off` turns the kitty keyboard protocol off both ways: no client asks its
  terminal for it (nor again after `suspend-client` or `lock-client`), and a
  pane's program that pushes, pops or sets kitty flags is ignored and is told no
  flags are on (`CSI ? u`), so it falls back to legacy keys by itself. Turning
  it off drops the flags programs had pushed; turning it on again does not bring
  them back. `extended-keys` stays tmux's and covers xterm-style extended keys
  only. With it `on`, the flags a kitty terminal is asked for are the server's
  to say, and the terminal is asked for none until the server says: once the
  client has told the server its terminal speaks the protocol, at attach and
  again after `suspend-client` or `lock-client`. 0.15.0's client pushed tmxr's
  own flags (1 and 4) itself as it attached. A change of flags pops those pushed
  and pushes the new ones (`CSI < 1 u CSI > flags u`). A terminal without the
  protocol is asked for nothing, as in 0.15.0.

### Changed

- **Dependencies updated to their latest releases**, among the locked ones mio
  1.2.5, uuid 1.29.2 and cc 1.11.2.
- **crossterm is gone from the build**: the hjkl crates (clipboard, config,
  layout, picker, picker-tui, xdg) are updated to 0.46.0, whose picker takes
  `ttyr`'s key events, so the pickers hand keys to it as read and tmxr no longer
  converts them to crossterm's or patches crossterm from kryptic-sh's fork.
- **`send-keys` types `F13` to `F24` and hjkl's `<…>` names** (`<C-b>`, `<CR>`)
  as text, as tmux 3.6 does, where it sent them as keys; `send-keys -K` still
  takes them as keys.
- **The flags a kitty terminal is asked for now follow the focused pane**:
  tmxr's own (1 and 4) and every flag the program the client's keys go to
  pushed, as focus moves between panes and windows, a popup opens or closes, and
  copy mode, a prompt, a menu or a held key table takes the keys (tmxr's own
  alone then). 0.15.0 asked for tmxr's own flags whatever the focused program
  wanted.
- **A pane under kitty flag 1 gets the protocol's own encoding of more keys**,
  as kitty sends them: Alt+Enter, Shift+Tab and Ctrl+Backspace as `CSI 13;3u`,
  `CSI 9;2u` and `CSI 127;5u` (were `ESC CR`, `CSI Z` and `0x08`), F1, F2 and F4
  as `CSI P`, `CSI Q` and `CSI S`, F3 as `CSI 13~` (were `SS3 P` to `SS3 S`), a
  cursor key `CSI A` in application cursor mode too (was `SS3 A`), a keypad key
  that types no text as its own number (`CSI 57421u` for the keypad's Page Up),
  and the Caps Lock and Num Lock state on every key not sent as text
  (`CSI 1;129A` for Up with Num Lock on).
- **The client takes and gives back its terminal through `ttyr`, not
  crossterm**, on every platform: raw mode, the alternate screen, bracketed
  paste, focus and colour scheme reports, the kitty flags, and their restore on
  detach, on a panic and around `suspend-client` and `lock-client`. On Unix raw
  mode and the size are still taken on standard input where it is a terminal, as
  crossterm took them, so a client with no controlling terminal (under a
  `setsid` launcher) still attaches; on Windows they are the console's (`CONIN$`
  and `CONOUT$`). Mouse capture no longer turns on urxvt's mouse form (mode
  1015), which tmux does not ask for either: on Unix still 1000, 1002, 1003 and
  SGR's 1006; on Windows 1003 and 1006 alone (1003 reports every button and
  motion), with the console's mouse records on and Quick Edit off while
  captured. `tmxr-client` no longer depends on crossterm.
- **The Windows client reads its console through `ttyr`**, not crossterm. Under
  Windows Terminal (`WT_SESSION` set) it turns on the console's VT input and
  Windows Terminal's win32-input-mode, so keys arrive as full key records and
  the rest as the terminal sends it: it asks the terminal what it speaks, as on
  Unix (synchronized updates, its colours, the kitty keyboard protocol, its
  XTVERSION name), reads its colour scheme reports (`#{client_theme}`, the theme
  hooks) and colour answers, and can be given modifyOtherKeys. Elsewhere
  (conhost, or ConPTY behind another terminal) it reads the console's key
  records, and asks the terminal only whether it takes synchronized updates and
  for its colours, where 0.15.0 asked nothing: frames there are drawn as one
  update, and panes asking for the default colours get the terminal's. A console
  key record's release is passed on: a program that asked for releases (kitty
  flag 2) gets the real one, not one made right after the press; Escape then a
  key within `escape-time` is still Meta and that key, though the console
  reports Escape's release between them. Pausing the input for `lock-client`
  wakes the reader rather than polling every 50 ms, so an idle Windows client no
  longer wakes.
- **The cursor colour reset the client writes as it gives its terminal back
  (`OSC 112`) ends with ST (`ESC \`) rather than BEL**, on every platform.
- **The client also asks its terminal for its name and version** (XTVERSION,
  `CSI > q`) and its type (DA2, `CSI > c`) when it attaches, as tmux does, and
  asks all its questions again on the way back from `suspend-client` and
  `lock-client`, where it asked only for the kitty keyboard protocol; a terminal
  too slow to answer in time keeps its earlier answers, and new colours reach
  the server.
- **The terminal's colour answers (OSC 10 and 11) are read in more forms**:
  besides every form 0.15.0 read (tmux's), `#rgb`, `#rrrgggbbb`, `rgbi:` and
  `rgb:` with one or three hex digits a channel, each of Xlib's numeric forms.
  Each channel's high byte is taken, as tmux takes it.

### Fixed

- **A shifted symbol with Alt reaches a pane from Windows as from any other
  terminal**: Alt+Shift+1 under modifyOtherKeys level 2 sends `CSI 27;3;33~`
  (`!` with Alt), where it sent `CSI 27;4;33~` with Shift kept. `ttyr` 0.3 reads
  a console key record's unshifted key from the keyboard layout.
- **Ctrl with a punctuation key works on Windows**: Ctrl+;, Ctrl+, Ctrl+. and
  the other OEM keys the console gives no character for were dropped by the
  client; they are now those keys, as their characters on a US layout (ttyr
  0.2).
- **A bracketed paste that never ends no longer stalls the client's input**:
  past 16 MiB without its end marker the paste is given up and the input after
  it read again (ttyr 0.2).
- **AltGr types its character on Windows**: AltGr+q on a German layout types
  `@`, and AltGr+l on a Polish one `ł`, where the Windows client read them as
  Ctrl+Alt with the character and sent `ESC NUL`, or nothing for a non-ASCII
  one. A real Ctrl+4 to Ctrl+7 from Windows Terminal is `C-4` to `C-7`, not
  `C-\` to `C-_`, and the keypad's keys are told apart from the main ones there
  and in conhost.
- **A resize while `lock-client` runs reaches the server on Windows**, where the
  console made no resize event with the client's raw mode off and the session
  kept its old size.
- **xterm's Meta modifier reads as `M-`, as tmux reads it.** A terminal outside
  the kitty keyboard protocol that has a Meta key apart from Alt (xterm can)
  sends it as modifier bit 8: Meta+Up as `CSI 1;9A`, and Meta+h at
  modifyOtherKeys as `CSI 27;9;104~`. 0.15.0 read that bit as Super and dropped
  it, so Meta+Up fired an `Up` bind and reached a pane as plain Up; it now fires
  `M-Up`'s and reaches a pane as Alt+Up does, as in tmux. Under the kitty
  protocol bit 8 is still Super, and kitty's own Meta is `Meta-`.
- **C-S-h is a key apart from C-h, as tmux 3.6 keeps them**: a bind on C-S-h
  fires on Ctrl+Shift+h from a kitty or xterm-tier terminal and C-h's on Ctrl+h,
  where binds took both as C-h. `C-S-H` names the same key as `C-S-h`; tmux's
  `C-H` (Ctrl with the upper-case letter alone) is a third.
- **`C-4`, `C-2` and `C-@` are their own keys**, as in tmux 3.6, not `C-\` and
  `C-Space`: `send-keys C-4` sends Ctrl+4 (52 at modifyOtherKeys level 2, where
  it sent 92) and a `C-\` bind no longer fires on a kitty terminal's real
  Ctrl+4. A legacy terminal's bytes still read as the keys tmux names them (0x1c
  as `C-\`, 0x00 as `C-Space`), as do the Windows console's records of them
  outside Windows Terminal (it reports 0x00 as Ctrl+Shift+2 on a US layout).
- **`send-keys C-A` sends 65 at modifyOtherKeys level 2**, as tmux does, where
  it was folded to `C-a` and sent 97; to a legacy pane both are still 0x01.
- **`send-keys` sends what tmux 3.6 sends for more names.** `S-Tab` is a key
  apart from `BTab` (Tab to a legacy pane, `CSI 27;2;9~` at level 2), as is
  `C-S-1` from `C-1` (`CSI 27;6;49~`, where it sent 5;49). A legacy pane gets
  Ctrl as tmux's input_key_vt10x maps it, so `C-!` is `1`, `C-;` is `;`, `C--`
  is 0x1f, and `C-é` and `C-S-1` are `é` and `1`, where each sent nothing; and
  the keypad's Enter is a newline, as tmux's table has it.
- **A client that panics pops its kitty keyboard flags once.** It added a panic
  hook popping them each time it took its terminal (at attach, and again after
  each `suspend-client` or `lock-client`), and popped them once more as it
  unwound, so a panic could pop them twice or more for the one push, and so pop
  the terminal's own flags. Its terminal is now given back once.
- **Alt+Shift keys reach binds as the keys they are, in terminals with the kitty
  keyboard protocol** (Alacritty, kitty, foot, Ghostty, WezTerm). `bind -n M-H`
  never fired (`M-h` ran instead); Alt+Shift with a digit or symbol arrived as
  the unshifted key, so `bind M-!` and copy mode's default `M-<`, `M->`, `M-{`
  and `M-}` binds never fired. They now arrive as M-H, M-! and M-<.
- **Alt+Shift keys reach panes with their Shift, in those terminals.** A legacy
  pane gets `ESC A` and `ESC !` where it got `ESC a` and `ESC 1`, as from a
  legacy terminal; a modifyOtherKeys pane gets the shifted character with Alt
  (`CSI 27;3;65~` for M-A), as tmux encodes M-A; a pane that pushed kitty flags
  gets a letter as its key with Shift (`CSI 97;4u`), and so does
  `send-keys M-A`, which sent `CSI 97;3u`.
- **Keys typed while an attaching client asks its terminal what it speaks are no
  longer lost**: keys that arrived before the terminal had answered were thrown
  away with the answers.
- **A real Ctrl+4 to Ctrl+7 from a terminal that reports them apart (the kitty
  keyboard protocol) reaches a pane at modifyOtherKeys level 2 as the digit**
  (`CSI 27;5;52~` for Ctrl+4), as tmux sends it, not as the C-\ to C-\_ a legacy
  terminal's control byte stands for. That byte (0x1c to 0x1f) now reaches a
  pane that pushed kitty flags as C-\ to C-\_ (`CSI 92;5u`), not Ctrl+4
  (`CSI 52;5u`).
- **A pane's program asking for its kitty keyboard flags (`CSI ? u`) is told
  only the flags tmxr encodes**. A program that pushed flags tmxr does not
  implement was told they were on and then got legacy keys.
- **A program that leaves the alternate screen without popping its kitty
  keyboard flags no longer leaves them on for the shell.** After an editor or
  pager that crashed, or exited without popping, the shell got kitty-encoded
  keys it could not read, such as `CSI 104;6u` for Ctrl+Shift+h. The main and
  alternate screens now keep a flags stack each, as the protocol has them, and a
  full reset (`ESC c`, `send-keys -R`) empties both.
- **A `run-shell` or `if-shell` whose job cannot start fails instead of
  hanging.** When the server could not start a thread for the job, the command
  client waiting on it never got a reply; it now gets
  `run-shell: could not start the job: …` (or `if-shell: …`) with status 1, and
  a job run from a bind shows that error in the status line.
- **A `pipe-pane` that fails to start no longer leaves its command running.**
  When the server could not start the pipe's thread it reported the error but
  left the shell command it had started running and unreaped; it is now killed
  and reaped.
- **A command client the server drops exits instead of waiting forever.** A
  client that was not attached, such as one blocked in `wait-for`, and that
  `server-access -d` removed, and a command client whose reply was dropped
  because its queue was full, were forgotten by the server but kept their
  connection open, so they hung. They now exit with
  `server closed the connection`: the server hangs up once a client's last
  message is sent (a Unix socket is shut down, a Windows named pipe is flushed
  and disconnected).

## [0.15.0] - 2026-11-09

### Breaking

- **`tmxr-term`'s `encode_key` takes the `extended-keys-format` option** as a
  fourth argument, a new `ExtendedKeysFormat`; a library caller passes
  `ExtendedKeysFormat::Xterm` for tmux's default.
- **`tmxr-term`'s `InputModes` has `asked_keys` and `conpty` fields**, the level
  a pane's program asked for and whether its pty is a ConPTY
  (`tmxr_term::pty::CONPTY`); a library caller building one with a struct
  literal sets them, or takes them from `..InputModes::default()`.
- **`tmxr-config`'s `Config` has an `extended_keys_format` field**, the
  `extended-keys-format` option; a caller building one with a struct literal
  sets it.
- **`tmxr-server`'s public structs gained fields**: `model::Pane::view` (view
  mode's screen), `copy::CopyMode::view`, `jobs::Work::Shell::show_in` (with the
  new `jobs::ShowIn`), and `mouse::Click` counts a run of clicks by `mods`,
  `location` and `pane` where it had `col` and `row`. A library caller building
  these with struct literals sets the new fields.

### Added

- **The `extended-keys-format` server option**, as tmux's: `xterm` (the default)
  or `csi-u`, the form a pane's program that asked for extended keys gets them
  in.

- **A pane's program can ask the terminal what tmux answers**: XTVERSION
  (`CSI > q`) answers `DCS >|tmxr` and tmxr's version, DECRQM (`CSI ? Ps $ p`,
  and `CSI Ps $ p` for insert mode) whether a mode is set, from what the pane
  keeps, for the modes tmux 3.8 reports, and DECRQSS (`DCS $ q SP q ST`) the
  cursor's style, else the `cursor-style` option's. Programs probing for a
  feature this way found none. Theme updates (2031) are answered as reset, as
  tmxr sends none unasked.

### Changed

- **`run-shell -t` and `run-shell -b` show their output in a pane's view mode,
  as tmux's**: `-t` printed to whoever ran it and `-b` dropped its output. Now
  `-t`'s pane, and for `-b` without `-t` the client's (else the current
  session's) active pane, enters view mode (`#{pane_mode}` `view-mode`, a copy
  mode over the output, colours kept) at its top, and more output is added
  without moving it; a command client gets nothing on its standard output. A
  failed command's `'…' returned N` line is shown there too.
- **The session picker previews in the whole client**: it is the list of
  sessions alone, and while it is open the client shows the highlighted session
  in its place, status line and all, so it is seen at full size. `Enter`
  switches to it; `Escape`, `q` or anything else that closes the picker leaves
  the client on its own session, which it never left (the sessions' order,
  `last-session` and `destroy-unattached` are untouched by looking).
  `choose-tree -N` shows no preview, as before. The window picker keeps its
  preview under the list.
- **The session picker marks sessions with news**: a green `+` where the current
  session has `*`, for a session that printed since a client last showed it
  (looking at it in the picker counts).
- **Dependencies updated to their latest releases**: the hjkl crates (clipboard,
  config, layout, picker, picker-tui, xdg) to 0.44.0, toml 1.2.0, and psm 0.1.32
  among the locked ones.

### Fixed

- **A client detached while it is behind on output exits, and says why**: a slow
  client whose queue was full lost the message telling it it was detached, and
  as nothing closes its connection it went on waiting, never exiting. The
  message now waits for room in the queue.
- **Resurrect saves are private and survive a clock set back**: saves, which
  hold each pane's command line, were written with the umask's modes; they are
  now readable by their owner alone (0600, in a 0700 directory, an older one
  closed on the next save) on Unix. And the prune ordered saves so that one
  written after the clock went back was the first deleted, leaving `last` naming
  a file that was gone; the save just written is now never pruned.
- **A split whose program cannot start gives its pane id up, as tmux's**: the
  next pane took the same id, and the failed one stayed in the window's pane
  order. Pane ids are now never given out twice.
- **A slow client no longer loses the cursor's shape, its colour or the title**:
  they go out with a frame only when they change, so a frame dropped on a full
  queue took a change with it for good. The next frame now sends all three
  again.
- **A double click counts anywhere on the same pane, as tmux's**: a second press
  counted toward a double or triple click only in the very cell of the first, so
  one that landed a cell off was two single clicks. As tmux does, a run of
  clicks now needs the same button and modifiers on the same pane (or the same
  part of the status line or border), wherever in it.
- **Clock mode is a mode, as tmux's**: `#{pane_in_mode}` is 1 and `#{pane_mode}`
  `clock-mode` while a pane shows the clock, so the default mouse binds treat it
  as tmux's do. A root-table bind now runs in clock mode rather than ending it,
  as clock mode has no key table of its own; only an unbound key, a mouse press,
  the wheel or `send-keys` from a client ends it, and none of them reaches the
  program. A `send-keys` with no client behind it is dropped, and mouse motion
  no longer ends the clock.
- **Extended keys are tmux's**: a program that asked for xterm's modifyOtherKeys
  (`CSI > 4 ; 1 m`, or any pane under `extended-keys always`) got C-; C-Enter
  and S-Enter as `CSI 59;5u`, `CSI 13;5u` and `CSI 13;2u`, where tmux sends
  xterm's `CSI 27;5;59~`, `CSI 27;5;13~` and `CSI 27;2;13~`; and one that asked
  for level 2 (`CSI > 4 ; 2 m`) got level 1, where tmux sends every modified key
  extended (C-a as `CSI 27;5;97~`, M-a as `CSI 27;3;97~`, BTab as
  `CSI 27;2;9~`). At level 1 the keys that go extended are tmux's too: C-S-h is
  `^H`, and C-?, C-BSpace and C-Escape go extended. Under
  `extended-keys always`, tmxr's default, every pane is at level 1, so a shell
  now gets C-BSpace, C-Escape, S-BSpace and C-? in extended form (C-BSpace as
  `CSI 27;5;127~`, not `^H`), as tmux under `always` sends them. A ConPTY pane
  (every pane on Windows) is the exception: conhost's input parser does not read
  xterm's extended form, so there `always` acts as `on`, and a program that did
  not ask for extended keys keeps the legacy bytes it got before. Ctrl with
  `` ` ``, `{`, `|`, `}` or `~` sends the control byte tmux sends below level 2
  (with no extended keys it sent nothing). `CSI > 4 n` turns modifyOtherKeys
  off, and a level past 2 asks for none, as in tmux, where tmxr ignored the one
  and took the other as level 2. A program that pushed kitty keyboard flags gets
  kitty's `CSI u` keys as before.

- **A pane's synchronized output is held, as in tmux 3.8**: a program that
  frames a redraw in `CSI ? 2026 h` … `CSI ? 2026 l` (Claude Code, Ink and
  ratatui apps) had each half-drawn frame drawn as it came, so it tore and
  flickered. The pane now goes on showing what it showed at the `h` until the
  `l`, a full reset, a resize, a switch to or from the alternate screen, or the
  hold timing out (`tmxr_term::sync::SYNC_TIMEOUT`, tmux's); DECRQM for mode
  2026 says whether it is held. A popup's program holds nothing, as in tmux.
  Unlike tmux, a full redraw of the pane (a palette change, copy mode, attaching
  or a window switch) does not end the hold early.

- **DA1 (`CSI c`) answers `CSI ? 1 ; 2 c`, as tmux does**: tmxr said it was a
  VT220 (`CSI ? 62 ; 22 c`), which tmux never answers.

- **A program that asked for the mouse sees the wheel sideways**: scrolling left
  or right (nvim with `nowrap`, for one) was dropped. As in tmux, it is buttons
  6 and 7, `MouseDown6Pane` and `MouseDown7Pane` (and their `SecondClick` /
  `DoubleClick` / `TripleClick` forms) for a bind, and goes to the pane's
  program when nothing binds it. Buttons 8 and up (back and forward) still do
  not arrive: crossterm cannot read them.
- **A double click no longer reaches a program that asked for the mouse as three
  presses**: the `DoubleClick` key that follows a second press went to the
  pane's program too, as a third press. tmux's `send-keys -M` passes it nowhere,
  and now so does tmxr's.
- **A click past column or row 223 reaches a program using the one-byte mouse
  form**: it was dropped, having no byte for the position. It is now clamped to
  the last one, as tmux does.
- **With `mouse off`, a program that asked for the mouse gets it**: nvim, htop
  or Claude Code in a pane saw no clicks, drags or wheel at all, as the client
  released the terminal's mouse and the server dropped every event. As in tmux,
  the terminal now reports the mouse while the active pane's program asks for it
  (not in copy mode, and not with a prompt or popup open; a menu takes it as
  with `mouse on`), and each event goes to the program in the pane under it,
  unbound and without focusing that pane. A pane whose program did not ask, the
  status line and the borders still get nothing, and with no program asking the
  terminal's own selection works as before. A press on a pane showing the clock
  ends the clock, as a key does.
- **A slow client no longer keeps a stale mouse or focus mode**: when its queue
  was full, the server dropped the message telling it to capture the mouse or
  ask for focus reports, and never sent it again; it now sends it with the next
  frame.
- **A picker lights the characters a search matched**: typing in the session,
  window, client or buffer picker lit characters at the start of each row (its
  key and mark) rather than the ones that matched, as the matches were found in
  a session's name and drawn on the whole row. They are now found in the row as
  shown, after its key and mark.
- **`source-file` prints what its file's commands print**: a `display -p` (or
  any command with output) in a sourced file printed nothing; its output is now
  `source-file`'s, nested files' included, in order, as tmux's.
- **`respawn-pane` keeps the pane's history**: the new program started on an
  empty screen with no history. As tmux's `screen_reinit`, the pane keeps its
  screen for it: the history stays, the alternate screen is left, and the modes,
  tabs and visible lines are reset.
- **A bind that sends its own key no longer kills the server**: a root bind
  running `send-keys -K` for its own key recursed until the server's stack ran
  out. Keys sent by `send-keys -K` from inside the binds they reach stop 50 deep
  with `too many nested keys` (tmux spins for ever on it).
- **A pane leaving its window loses the mark**: `break-pane` (and `join-pane`,
  `move-pane`) left the moved pane marked, where tmux's `window_lost_pane`
  clears it.
- **`resize-pane -Z` on another pane makes the active one the last**:
  `last-pane` afterwards went to the pane before that, where tmux's
  `window_zoom` makes the zoomed pane active as `select-pane` would.
- **Formats nest 99 deep, as tmux's**: past 10 nested formats (`#{?…}` in
  `#{?…}`, `#{E:…}` and the like) tmxr expanded nothing, where tmux goes to its
  `FORMAT_LOOP_LIMIT`.
- **A read-only client can no longer make buffers**: `capture-pane` without `-p`
  (from a bind, say) wrote a paste buffer for an `attach -r` client; it is
  refused now, and `capture-pane -p` still looks.
- **Killing the current window clears the next one's alerts**: the window that
  became current kept its bell, activity or silence flag, where tmux's
  `session_set_current` clears them as `select-window` does.
- **A window id is a destination**: `move-window -t @1` and `-t sess:@1` (and
  `link-window`) said `can't find session` or `can't find window`; a window id
  alone names its window where it is, and after a session the session's window,
  as tmux's. A destination index in use says `index in use: N`, as tmux's
  `move-window` does.

## [0.14.0] - 2026-11-01

### Breaking

- **`tmxr-command`'s `MouseAction` has a `Move` variant**, for the mouse moving
  with no button held; a library caller matching it exhaustively adds an arm. It
  has no key name, as tmux has none, so no table binds it.

### Fixed

- **A program that asked for all motion sees the mouse move**: in any-motion
  mode (1003, as crossterm programs such as gpur ask for) motion with no button
  held was dropped, so hover never reached the program. It now goes to the
  pane's program, as tmux's does.
- **A program that asked for the mouse sees a drag where it is**: with mouse
  reporting on (Claude Code, for one), each drag motion and the release were
  sent at the cell the button went down in, so a program's own drag selection
  never grew. `send-keys -M` now reports every event at its own cell, as tmux's,
  while the drag's key still belongs to the pane it started in.

## [0.13.0] - 2026-10-29

### Breaking

- **`tmxr-config`'s `pane_base_index` is a `u16`** (in `WindowOptions` and
  `OwnOptions`), as tmux bounds `pane-base-index` at 65535; a library caller
  reading it as a `u32` converts with `u32::from`.

### Fixed

- **A format no longer takes the server down with a huge precision or padding**:
  `#{e|+|f|70000:1,2}` prints its 70000 decimals, as tmux's, where Rust's
  formatter panicked past 65535, and a padding past a C `int`
  (`#{p99999999999:x}`) pads nothing, as tmux's, rather than aborting on the
  allocation. A negative precision gives C's default of 6.
- **A command file that sources itself no longer crashes the server**:
  `source-file` stops 50 files deep with `too many nested files`, as tmux's,
  rather than recursing until the stack ran out. An error from a command as a
  file runs is now shown as the command's own, without the file's `path:line:`,
  as tmux shows it; one in reading the file keeps its place. The server now runs
  on a thread with an 8 MiB stack on every platform, so that limit (and a deep
  layout's) holds on Windows, whose main thread has 1 MiB.
- **A huge scrollbar no longer crashes the server**: a `pane-scrollbars-style`
  of `width=40000,pad=40000` overflowed adding the two; each pane now keeps a
  column beside the bar, as in tmux.
- **`resize-pane -x` / `-y` take a percentage only up to 100**, as tmux's:
  `-x 4294967295%` overflowed and took the server down, and one past 100 resized
  past the window.
- **A layout nested past 1000 splits no longer crashes the server**:
  `select-layout` refuses it as an invalid layout rather than reading it by
  recursion until the stack ran out. No window a terminal can show nests near
  that deep; tmux 3.6 reads such a string.
- **A full reset (`ESC c`) turns a pane's extended keys off**: a program that
  set the kitty keyboard flags or `modifyOtherKeys` and then reset the terminal
  (or crashed, with the shell resetting it) left the shell getting `^[[120;5u`
  for `C-x`; it now gets `^X`, as under tmux.
- **Copy mode finds wide characters next to each other**: searching for `日本`
  in `日本語` found nothing, as each wide character's second column read as a
  space. A search now compares columns as tmux's does, and its highlight covers
  both columns of each wide character it matched.
- **`set-buffer -a` appends only to the buffer `-b` names**, as tmux's: without
  `-b` it makes a new buffer of the data rather than joining it to the newest.
  `delete-buffer` of a buffer that is not there says `unknown buffer: NAME` (or
  `no buffer`), where it succeeded silently.
- **Formats read four more things as tmux's do**: `#,` (and `##`, `#}`, `#:`) is
  an escape, not a place to split a comparison's arguments, so `#{==:a#,b,a#,b}`
  is 1; `#{s/a/b:…}` needs no closing `/`; `#{=N:…}` cuts to N columns, leaving
  out a wide character past them (`#{=3:日本語}` is `日`); and `#{=0:…}` keeps
  the whole value, where it gave nothing.
- **Options take tmux's forms**: a flag's word in any case (`set -g mouse On`)
  and an empty value toggles it; `set -su` puts a server option back to its
  default where it said `needs a value`, and `set -sa` adds to a string server
  option (`copy-command`, `default-terminal`, `editor`, `history-file`) where it
  replaced it. `pane-base-index` stops at 65535, as tmux's, so a pane's number
  cannot overflow.
- **`^a` names `C-a`** in `bind-key`, `prefix` and every other key name, as in
  tmux; `^` alone is still the key.
- **A `~` opening double quotes is the home directory** in a tmux command file
  or command line, as tmux's lexer has it: `"~/notes"` expands, `'~/notes'` does
  not.
- **Home and End reach programs as tmux sends them**, `ESC [ 1 ~` and
  `ESC [ 4 ~` (the `tmux-256color` terminfo's `khome` and `kend`) whatever the
  cursor key mode, where they were `ESC [ H` / `ESC [ F` (`ESC O H` / `ESC O F`
  in application mode), which ncurses programs read as three loose bytes. With a
  modifier they stay `CSI 1;m H` / `F`, and under the kitty keyboard protocol
  kitty's own `CSI H` / `F`.
- **`copy-mode -e` leaves at the bottom after `halfpage-down` too**, and with a
  selection made, as tmux's: it left only after `scroll-down` or `page-down`
  with nothing selected.
- **Targets read as tmux's do**: a bare number that is no pane of the current
  window names a window (`send-keys -t 1`), where it was `can't find pane`; a
  destination's `+N` / `-N` counts from the current window (`new-window -t +1`),
  where `+1` was index 1; and a window or pane id in a session group names the
  member active last, where it was the first by number.
- **Panes and windows move and select as tmux's do**: `swap-window` selects as
  tmux 3.6 does (with `-d` the index swapped into, without it the index it had),
  where it did the reverse; `join-pane` without `-d` makes the target's window
  current; `last-pane` in a window of two with no last pane takes the other one,
  where it said `no last pane`; and the window `break-pane` (or a pane closing)
  leaves takes its last pane as active and keeps no last pane, so
  `kill-pane -t '{last}'` can no longer reach the pane that moved away.
- **`respawn-pane` keeps what is the pane's**: its own options, hooks, input
  turned off (`select-pane -d`), `pipe-pane` and last search. A pane with
  `set -p remain-on-exit on` closed when the respawned program ended, which
  could take the server down with its last pane.
- **A window is sized again when a client leaves**: detaching, losing the
  connection or `switch-client` away now re-sizes the windows it was sizing, as
  tmux's `server_client_lost` does, so a window shrunk for a small client grows
  back once it goes, where it stayed small until the next resize. A change of a
  window's latest client re-sizes it too, for `window-size latest`.
- **`detach-client` and `suspend-client` from a shell act on the best client**,
  as tmux's target client, where they did nothing; `detach-client -a` spares
  that target, not the caller.
- **Nesting is refused only into the same server**: the client refused to attach
  whenever `$TMXR` was set, so `tmxr -L other` inside a tmxr pane failed; it now
  refuses only when `$TMXR` names the server it is attaching to.
- **Enter on a disabled menu item runs nothing**: an item the mouse left
  selected ran on Enter though its name starts with `-`; the menu now closes (or
  with `-O` stays), as tmux's.
- **A buffer edited from `choose-buffer` is written readable by its owner
  alone** (`0600`), as tmux's `mkstemp` makes it, where it was `0644` in the
  shared temp directory.

## [0.12.2] - 2026-10-29

### Fixed

- **Copy mode's `#{top_line_time}` follows tmux's line times through a resize**:
  a line a taller pane takes back from the history keeps its time, where it gave
  0, and a line a shorter pane pushes into the history takes none, where it took
  the time of the resize. Only output scrolling a line in stamps it, as tmux's.

## [0.12.1] - 2026-10-29

### Changed

- **Dependencies updated to their latest patch releases**, among them
  unicode-width 0.2.3 (the widths the `w:` format modifier counts), rustix 1.1.6
  and pest 2.9.5.

### Fixed

- **A client that detaches or goes away no longer holds up a pane's answers**: a
  palette colour asked of its terminal is dropped with it, as tmux drops it, so
  the program's other answers (DA1, say) reach it at once rather than after the
  2-second wait for an answer that cannot come.
- **An option index that is not a number is refused as tmux refuses it**:
  `set -g update-environment[x] …` and `show -g status-left[]` say
  `ambiguous option`, where tmxr said `invalid option`, and `-q` silences it.
- **Copy-mode searches match and count as tmux's**: a text search's matches no
  longer overlap (`aa` in `aaaa` is two, not three), in the highlighting and in
  `#{search_count}`; a match can run past a wrapped line's end onto the next
  row, where tmxr found only matches within a row; and under vi keys a search
  down starts after the match the cursor is on, even from inside it, rather than
  one cell on.

## [0.12.0] - 2026-10-26

### Breaking

- **The client-server protocol is now 13** (the client sends its terminal's
  answers to colour queries): after upgrading, a running server must be
  restarted (`tmxr kill-server`); the client says so if it meets one.

### Added

- **A palette colour a program asks for and has not set is asked of the
  terminal**, as tmux asks it: a pane's `OSC 4 ; n ; ?` for an entry it never
  set goes to the terminal of the client on its window that was used last, and
  the answer is passed on; the program's other answers wait behind it, for up to
  2 seconds if the terminal never answers. Where no such client can be asked (a
  Windows client, or none attached), the query goes unanswered as before.
- **The terminal's colours are asked again when it changes theme**: when a
  client's terminal reports a switch between light and dark, and on a resize at
  most every 30 seconds, it is asked for its foreground and background again, as
  tmux asks, so a program's OSC 10 / 11 query gets the colours it shows now
  rather than those from attach. Seen in foot 1.28, switched by `SIGUSR2` and
  `SIGUSR1`.

### Changed

- **Dependencies updated to their latest releases**, among them the hjkl crates
  (0.43: the session and window pickers, layouts, config and XDG paths) and
  interprocess 2.4.7, whose split socket halves tmxr no longer uses (deprecated
  there) in favour of sharing one stream between its reading and writing
  threads.

### Fixed

- **A program's answers come in the order it asked**: answers to OSC 10, 11 and
  12 colour queries and to `CSI ? 996 n` went after every other answer to the
  same output, so a program that asks for DA1 last, to know when the terminal
  has answered, took them as missing.

## [0.11.0] - 2026-10-26

### Breaking

- **The client-server protocol is now 12** (the client sends its terminal's
  color scheme): after upgrading, a running server must be restarted
  (`tmxr kill-server`); the client says so if it meets one.

### Added

- **Blink, hidden and struck-through text**: a program's SGR 5 / 6, 8 and 9 are
  drawn on the client's terminal, as tmux draws them, and `capture-pane -e`
  writes them and the overline (SGR 53, written `5:3` as tmux writes it). tmxr
  dropped all four before. Like tmux, tmxr keeps the overline but does not draw
  it.

- **`#{top_line_time}`**: when the copy-mode view's top line went into the
  history, as tmux keeps a time for each line of history, so the default
  position indicator shows it (`16:49 [25/25]`) as tmux's does. A line keeps its
  time through a rewrap; rows a rewrap makes have none, as tmux's.

- **`copy-mode-position-format`, `copy-mode-position-style`,
  `copy-mode-selection-style` and `copy-mode-mark-style`**, tmux's options: the
  position indicator is drawn from its format (tmux's default adds the last
  search's result count), the selection in its own style, and the `set-mark`
  line in the mark style with the marked cell's colours swapped.

- **Copy mode's search formats**: `#{search_present}` while a search's matches
  are marked, `#{search_count}` over every line, `#{search_match}` (the match at
  the cursor), `#{search_count_partial}` and `#{search_timed_out}`; and
  `#{rectangle_toggle}`, `#{copy_cursor_line}` and `#{copy_cursor_hyperlink}`,
  as tmux's.
- **`#{buffer_name}`, `#{buffer_sample}`, `#{buffer_size}`, `#{buffer_full}` and
  `#{buffer_created}` outside a buffer list**, as the newest buffer's, as
  tmux's.

- **`#{selection_start_x}`, `#{selection_start_y}`, `#{selection_end_x}`,
  `#{selection_end_y}` and `#{selection_active}`**, as tmux's; and
  `#{selection_present}` is 0 while the selection's ends are the same cell, as
  tmux's.

- **Lines rewrap when a pane's width changes**, as tmux's reflow: a wrapped line
  joins and splits again at the new width, its history too, and the cursor keeps
  its place in its line. Under a program on the alternate screen, the normal
  screen is rewrapped as the program leaves it, and copy mode rewraps what it
  shows, its cursor keeping its place. Before, rows were cut or padded where
  they stood.
- **`clear-history -H` clears the pane's hyperlinks**, those on its screen
  included, as tmux's does.
- **The client's theme follows its terminal**: where the terminal reports its
  color scheme (mode 2031, as foot does), `#{client_theme}` is `dark` or `light`
  and the `client-dark-theme` / `client-light-theme` hooks run as it changes, as
  tmux's do. A program's own `CSI ? 996 n` is answered with its pane's scheme:
  light or dark by its background's brightness, else its clients' theme.

### Changed

- **A `#()` job in a format is stopped with SIGTERM**, as tmux stops it, where
  tmxr killed it outright (SIGKILL) and waited for it; a job that traps SIGTERM
  can now tidy up, and one that ignores it no longer holds up the server.

- **Copy mode takes far less memory**: its copy of a pane's lines keeps each
  line as its text and runs of styles instead of 48 bytes a cell, so entering
  copy mode over a full 50000-line history of 80-column lines adds 8–15 MB to
  the server where it added 190 MB (measured over plain and over coloured
  lines).

- **Each pane's terminal emulator is
  [vt1k](https://github.com/kryptic-sh/vt1k)**, kryptic-sh's own, in place of
  vt100: it behaves as vt100 with tmxr's fork did (checked by a differential
  test), and packs the rows of history, so a pane's full 50000-line history
  takes about a seventh of the memory (21 MB against 155 MB for 80-column
  lines). Where vt100 panicked on some input it does not.

- **A config with a bad setting keeps the rest**: an unknown option or a value
  of the wrong kind leaves out only that setting, and the first client to attach
  is told which, as tmux keeps the config lines that work; tmxr used to start
  with the defaults instead. A file that is not TOML still gives the defaults.
  `source-file` of a `.toml` likewise applies its good settings and names the
  bad ones.
- **tmxr is no longer published to crates.io**: it builds against a fork of
  crossterm that a published crate cannot take, so `tmxr-cli` on crates.io stays
  at 0.9.0. Install from a release or package, or with
  `cargo install --locked --git https://github.com/kryptic-sh/tmxr tmxr-cli`.

### Fixed

- **The client keeps up with input that does not stop** (on Linux and macOS): a
  burst longer than one read is read a buffer at a time, its keys handed on as
  they are parsed, where the client's reader parsed all of it first, waiting
  past its timeout and holding the keys back.

- **A program's full reset (`ESC c`) no longer stops its pane rewrapping** on a
  width change; a full reset now also stops focus reports, as tmux's does.
- **A program's `ESC 7` cursor survives its use of the alternate screen**:
  switching with mode 1049 saved the cursor over it, where tmux keeps the two
  apart.

- **A terminal resized while its client attaches gets the session at its new
  size**: a resize between the client's start and its first read of input, as a
  tiling window manager such as Hyprland makes when it places a new window, was
  lost and the session kept the size the terminal had at start.

- **Insert mode and autowrap turned off draw as tmux's**: a program's `CSI 4 h`
  makes its text push the rest of the row right, and `CSI ? 7 l` keeps text at
  the last column instead of wrapping. tmxr showed both in `#{insert_flag}` and
  `#{wrap_flag}` but drew as with insert off and wrap on.

- **A copy-mode cursor past the last column shows a `$` at the row's edge**, as
  tmux's does when a rectangle selection's end of line takes it there.

- **Underline styles and colours are kept and drawn**, as tmux's: double, curly
  (Neovim's undercurl), dotted and dashed underlines (`CSI 4:n m`, `CSI 21 m`)
  and the underline's colour (`CSI 58 … m`, `59`) reach a terminal that draws
  them (`TERM` naming Alacritty, foot, WezTerm, VTE, tmux, kitty or Ghostty),
  and a plain underline any other; `capture-pane -e` writes them as tmux's does.
  Before, an SGR holding any of them was dropped whole, so such text had no
  underline at all, and `CSI 4;58;2;255;0;0 m` lost its underline too. RGB
  colours in their colon form (`38:2::r:g:b`) are read as well. A pane's history
  takes about an eighth more memory (each cell 36 bytes, from 32: 138 to 155 MB
  for 50000 full lines of 80 columns, release build), and copy mode's copy of it
  a fifth more.

- **The server's thread reading a client no longer wakes for each frame it sends
  that client** (Linux, Unix sockets): it waited in `read`, which Linux wakes
  whenever the client takes data off the socket; it now waits in `poll` for
  input. An idle attached session wakes the server a third less often.

- **A copy-mode selection is highlighted as tmux's**: a line selection up to its
  last line's text, not across the pane; under emacs keys without the cell at
  its end; and an upward selection begun at a line's start leaves that line out,
  as tmux's `screen_check_selection` draws them.

- **The current search match is drawn as tmux's**: the match the cursor is
  anywhere in, or under emacs keys after a search down the one just before the
  cursor; tmxr drew it only with the cursor on its first character.

- **A line or word selection moves by lines as tmux's**: after `select-line` or
  `select-word` a move up or down puts the cursor at its line's end, or at its
  start once the selection has turned round at its first line, and `history-top`
  / `-bottom` turn it round as tmux's do. The selection's start and end keep the
  words and lines they snapped to through `other-end` and `stop-selection`, and
  `select-line` with a count selects that many lines.

- **Copy mode's searches place the cursor and view as tmux's**: a match off the
  screen is shown a quarter of the screen up from the bottom (also for bracket
  and paragraph moves), `jump-to-mark` puts the mark's line at the top, and
  under emacs keys a search down starts at the cursor and leaves it just past
  the match. Searching the same text again keeps the marks and count it had when
  it finds nothing, as tmux's.

- **Copy mode's word moves and bracket matching follow tmux's, by `mode-keys`**:
  under emacs keys `next-word-end` and `next-space-end` stop just past the word
  and `previous-word` stops at a line ending in a blank; `select-word` takes a
  one-letter word with what follows it as tmux's does;
  `previous-matching-bracket` under vi keys moves only from a closing bracket,
  and under emacs keys both bracket matches try the cell beside the cursor, then
  move by a word, as tmux's. tmxr searched along the line for any bracket.

- **Copied text follows `mode-keys`, as tmux's**: under emacs keys the character
  under the cursor is left out; under vi keys a selection reaching past its last
  line's text keeps that line's newline, so `copy-line` copies the line with its
  newline. A wrapped line copied to its end keeps its trailing blanks.
  `copy-line` and `copy-end-of-line` clear the selection after, where tmxr kept
  it.

- **A search's highlights are cleared by the commands that clear tmux's**: any
  command but a search, a move under vi keys, `toggle-position` and the
  `-no-clear` copies; before, they stayed until the next search.
- **An incremental search whose text does not start with `=`, `+` or `-`
  searches nothing**, as tmux's; tmxr took its first character as the prefix and
  searched for the rest.

- **Copy mode's `scroll-up` and `scroll-down` move the cursor with the view**,
  keeping its row on the screen and its column as `cursor-up` / `-down` do,
  where the cursor stayed on its line until the view left it behind; and
  `history-bottom` goes to the last line's end, as tmux's.
- **`other-end` keeps where the selection began**: it moves the cursor between
  the selection's ends without swapping them, so `other-end` after
  `stop-selection` goes to the end tmux's does.

- **`top-line`, `middle-line` and `bottom-line` go to the row's start** in copy
  mode, as tmux's do, and `middle-line` to tmux's middle row on an even number
  of rows; `#{copy_cursor_word}` follows a word across a wrapped line, as
  tmux's.

## [0.10.0] - 2026-10-23

### Breaking

- **A client whose session is destroyed detaches**, as tmux's does by default:
  tmxr always moved it to the session used last. The new `detach-on-destroy`
  session option takes tmux's values (`on`, `off`, `no-detached`, `previous`,
  `next`); `set -g detach-on-destroy off` keeps the old behaviour, and the
  client flag `no-detach-on-destroy` (`attach -f`, `refresh-client -f`) keeps
  one client attached where `on` would detach it.
- **The Unix socket directory is `/tmp/tmxr-<uid>`** (or under `$TMXR_TMPDIR` or
  `$TMPDIR`), no longer under `$XDG_RUNTIME_DIR`: logind deletes that directory
  when the user's last session ends, so a server left running across a logout
  could no longer be reached. A running server renews its socket's status time
  each hour, as tmux does, so a cleaner of old files in `/tmp` (systemd-tmpfiles
  on Arch, after 10 days) leaves it. A server started by an earlier tmxr is
  reached with `TMXR_TMPDIR=$XDG_RUNTIME_DIR tmxr kill-server`.
- **`customize-mode` refuses `-a` and `-F`**, which it accepted and ignored:
  tmux's has no `-a`, and its `-F` formats tree lines tmxr's picker does not
  have.
- **The client-server protocol is now 11** (the client sends its process id, for
  `#{client_pid}`, its terminal's device, for `#{client_tty}`, its terminal's
  colours, and the input events it reads together as one message; the server
  tells it whether to ask for focus reports, `focus-events`, and what to run in
  its place, `detach-client -E`): after upgrading, a running server must be
  restarted (`tmxr kill-server`); the client says so if it meets one.
- **`break-pane -t` is the window the pane becomes**, as tmux's, not the pane to
  break: that is `-s` now (the current pane without it). `-t` takes an index
  (`-t :5`), `-a` / `-b` place it next to the target window, and `-n` names it
  (automatic-rename off). A window's only pane no longer refuses: the window
  moves, as tmux's.

### Added

- **Pane, session and user ranges in the status line**: `status-format`'s
  `#[range=pane|%N]`, `#[range=session|$N]` and `#[range=user|text]` take clicks
  as tmux's do, and `#{mouse_status_range}` names the range clicked (a user
  range's text), for status-line buttons of a config's own.
- **A program's palette is its pane's**: the colours of the 256 a program sets
  with OSC 4 (base16-shell and the like) are drawn as it set them in its pane,
  and its OSC 4 queries for them answered, as tmux does; OSC 104 unsets them.
- **A program's default colours are its pane's**: the foreground and background
  a program sets with OSC 10 / 11 (reset by OSC 110 / 111) are the pane's, drawn
  and shown by `#{pane_fg}` / `#{pane_bg}`, as tmux's, under `window-style` in
  an inactive pane and over it in the active one.
- **Colour queries are answered**: a program asking for the default foreground,
  background or cursor colour (`OSC 10`, `11`, `12` with `?`, as editors do to
  pick a light or dark theme) gets the colour `window-style` /
  `window-active-style` or the cursor's colour gives, else the client terminal's
  own (the client asks its terminal at attach, as tmux does), as tmux answers,
  ended as its query was.
- **A program's cursor colour reaches the terminal**: the cursor colour the
  active pane's program sets with OSC 12 (read as tmux reads X11 colour
  specifications, and reset by OSC 112) is given to the client's terminal, as
  tmux does, and reset when the client leaves; the new `cursor-colour` pane
  option gives one where the program sets none. `#{cursor_colour}` shows it, and
  `#{cursor_very_visible}` the very visible cursor of `CSI 34 l`.
- **`#{alternate_saved_x}` and `#{alternate_saved_y}`**: where the cursor was
  when the pane's program last switched to the alternate screen with
  `CSI ? 1049 h`, as tmux's (4294967295 until it has).
- **`capture-pane -a`** captures the normal screen a program on the alternate
  screen hides (an editor, a pager), as tmux's; without an alternate screen it
  fails with `no alternate screen`, or with `-q` captures nothing.
- **Hyperlinks (OSC 8)**: a link a program prints (`ls --hyperlink`, a
  compiler's diagnostics) reaches the terminal through tmxr, as through tmux,
  and `#{mouse_hyperlink}` gives the one under the mouse, so the pane menu's
  "Type" / "Copy" link items show; copy mode keeps them too. The `vt100` tmxr
  builds against keeps them (doy/vt100-rust#51).
- **Copy mode's `next-prompt` / `previous-prompt`**, as tmux's: with shell
  integration (OSC 133), move to the start of the next or previous prompt, or
  with `-o` of a command's output, throughout the history.
- **`source-file` runs tmux command files**: a file not named `.toml` (a
  `.tmux.conf`) is read as tmux's: each line's commands, `{ … }` blocks over
  several lines, `\` line continuations, `NAME=VALUE`, `%hidden` and `%if` /
  `%elif` / `%else` / `%endif`, the whole file read before any of it runs. A
  command that does not parse stops the file with `path:line: error`, as tmux's.
- **`source-file -v`** shows what a file set, as the commands that set it
  (`set-option -g`, `bind-key` / `unbind-key`, `set-hook -g`), each after the
  file's path, as tmux's `-v` shows a file's commands.
- **`source-file` takes several paths and globs**, as tmux's:
  `source-file ~/.config/tmxr/conf.d/*.toml extra.toml` applies each file in
  turn, a later one winning; a path matching nothing is an error unless `-q`.
- **X11's colour names**, as tmux's: `#{c:orchid}`, and styles such as
  `fg=NavyBlue` or `bg=grey50`, take the 578 names tmux 3.6 knows, ignoring
  case. Styles also take `grey` / `gray` with a percentage, which only `c:` took
  before.
- **The `w:` format modifier**, as tmux's: the width the expanded text takes on
  screen (`#{w:#{pane_title}}`), where `n:` gives its length in bytes. Styles
  take no width, `##` counts as one `#`, and a wide character as two.
- **`#{session_bell_flag}`, `#{session_activity_flag}` and
  `#{session_silence_flag}`**: 1 when any of the session's windows has that
  alert for it. tmux 3.6 has them but looks at one window only (the first for a
  bell, the format's own window for the others), so it can say 0 where a later
  window is alerted; tmxr looks at every window.
- **Synchronized updates** (Linux and macOS): a client asks its terminal at
  attach whether it takes DEC mode 2026 (DECRQM) and, where it does, writes each
  frame as one synchronized update, so the terminal never shows a frame half
  drawn. tmux sends them only where terminfo or `terminal-features` says so.
- **SIGUSR1 binds the server's socket again** (Unix), as tmux's does: a server
  whose socket file was removed is reached again after `kill -USR1 <pid>`, its
  sessions kept.
- **`#{cursor_shape}` and `#{cursor_blinking}`**, as tmux's: the cursor the
  pane's program set (`block`, `underline`, `bar` or `default`) and whether it
  blinks.
- **`#{pane_tabs}`**, as tmux's: the columns of the pane's tab stops.
- **`#{scroll_region_upper}` and `#{scroll_region_lower}`**, as tmux's: the
  pane's scroll region.
- **`#{insert_flag}`, `#{wrap_flag}` and `#{origin_flag}`**, as tmux's: insert
  mode, autowrap and origin mode as the pane's program set them.
- **`#{window_cell_width}` and `#{window_cell_height}`**, tmux's 16 and 32: the
  pixel size tmux gives a cell when the terminal reports none.
- **`#{command}`**, as tmux's: the name of the command whose formats are
  expanding (`display-message`, a hook's `set-option`).
- **`#{pane_fg}`, `#{pane_bg}` and `#{sixel_support}`**: a pane's default
  colours from `window-style` and, for the active pane, `window-active-style`,
  named as tmux's; `sixel_support` is 0, as tmxr draws no sixel images.
- **`#{pane_unseen_changes}`**, as tmux's: 1 once the pane prints while in copy
  mode, through `refresh-from-pane`, until copy mode ends.
- **The `editor` server option and `choose-buffer`'s `e`**, as tmux's: the
  highlighted buffer opens in `editor` (`$VISUAL`, else `$EDITOR`, else
  `/usr/bin/vi`; Notepad on Windows) in a popup, and what the editor saves is
  the buffer once it exits successfully; the picker is back after, its rows
  showing the edit.
- **`escape-time`** takes effect, as tmux's: set above 0, an Escape with a key
  pressed within it is Meta and that key, and a lone Escape goes once it is up.
  tmxr's default stays 0.
- **The command prompt's Tab opens a menu of the names a word could be**, as
  tmux's, when they share no longer start: under the word, picked with Tab, the
  arrows, a digit or Enter, Escape keeping the word; after `-t` / `-s` and in a
  `target` prompt, a menu of the sessions; after `-tname:` and in a
  `window-target` prompt, the session's windows, one completed at once. A menu
  shows at most ten names, or what fits.
- **strftime's week numbers and the C locale's date and time** in formats: `%U`,
  `%W`, ISO `%V` / `%G` / `%g`, `%x`, `%X` and the zone's offset `%z`, as tmux's
  (glibc's), where they were kept as written.
- **A pane keeps its last copy-mode search**, as tmux's: `#{pane_search_string}`
  shows it after copy mode ends, and in the next copy mode `search-again` (`n`)
  repeats it upwards.
- **`#{tree_mode_format}`, `#{buffer_mode_format}` and
  `#{client_mode_format}`**, tmux 3.6's default `choose-*` formats, so
  `#{E:tree_mode_format}` expands as tmux's.
- **`#{pane_format}`, `#{window_format}` and `#{session_format}`**, as tmux's: 1
  for the kind of thing a format is expanded for, so a `#{W:…}` row or a
  `list-windows` line is a window though it carries the window's active pane.
- **`#{pane_tty}`**, as tmux's: the pane's terminal device on Unix, which
  scripts hand to `ps -t` (vim-tmux-navigator's `is_vim` check among them);
  empty on Windows, where a ConPTY has none.
- **`#{client_tty}`**, as tmux's: the client's terminal device on Unix
  (`/dev/pts/3`), empty on Windows, whose console has none.
- **The `strikethrough`, `blink` and `hidden` style attributes**, as tmux's, and
  its underline styles drawn as a plain underline.
- **Keys for the `choose-*` rows and `-K`**, as tmux's: each row of
  `choose-tree`, `choose-client`, `choose-buffer` and `find-window` shows a key
  (0 to 9, then M-a to M-z, or what `-K` gives it), and that key chooses the row
  while the query is not being typed.
- **`#{buffer_full}` and `#{buffer_created}`**, as tmux's.
- **`#(command)` in formats**, as tmux's: the command runs in the background
  with the session's shell and directory (again at most once a second while a
  format names it, at once when its expanded text changes, the run before
  stopped), and the format shows the last line it printed: in the status line,
  the line once it has printed one. A job no format has started for an hour is
  dropped, and the server's exit stops every run.
- **`window-status-bell-style` and `window-status-activity-style`**, as tmux's:
  a window's entry with a bell alert takes the bell style, else with an activity
  or silence alert the activity style, unless `default` (tmxr's defaults, where
  tmux's are `reverse`).
- **`message-line` and styled messages**, as tmux's: a message or the prompt
  takes the status line `message-line` names (0 to 4, the last there is when
  fewer), and `display-message`'s text is laid out by its `#[…]` styles rather
  than showing them; other messages stay plain text.
- **Formats read option values**, as tmux's: `#{status-justify}`,
  `#{E:pane-status-style}` and any other option name give the option's value for
  the pane, window, session or server. `pane-status-style`,
  `pane-status-current-style`, `session-status-style` and
  `session-status-current-style` are added, which tmux's second and third status
  lines use.
- **`status 2` to `5` and `status-format`**, as tmux's: `status` takes `off`,
  `on` or 2 to 5 lines, and each line after the first is drawn from its
  `status-format` item (tmux's defaults: the panes, then the sessions), laid out
  by `align`, `fill` and the `default` styles; a `status-format[0]` set apart
  from tmux's default is drawn the same way, a click reaching its left, right
  and window ranges. The config file's `[status] status` takes those names
  (still `true` / `false`) and gains `format`.
- **Tab completion in the command prompt**, as tmux's: the word at the cursor
  completes to a command name or alias (and after the first word an option name
  or layout) with a space after when one matches, or as far as the matches
  agree; `-t` / `-s` words complete session names as `-tname:`, and a
  `command-prompt -T target` prompt completes any word as a session.
- **Empty panes, `split-window -I` and `display-message -I`**, as tmux's:
  `split-window ''` or `split-window -I` makes a pane with no program (no pid,
  `#{pane_dead}` 1, the cursor hidden, typed keys going nowhere), and `-I` shows
  what was piped into the command in it, each newline starting a line;
  `display-message -I` shows more there and refuses a pane running a program.
- **`display-message -a`**, as tmux's: every format variable with a value, as
  `name=value` lines sorted by name.
- **`capture-pane -T`**, and `-N` and `-J` as tmux's: each line runs to what
  tmux allocates for it (a quarter, half or all of the width) or, with `-T` or
  `-J`, to its last written cell, where `-N` padded every line to the pane's
  width and `-J` cut written trailing spaces; a never-written line is empty.
- **`choose-tree`, `choose-client` and `choose-buffer` `-F`, `-f`, `-O` and
  `-r`**, as tmux's: `-F` sets each row's text, `-f` filters them (`choose-tree`
  keeps the sessions and windows with a pane that passes), `-O` sorts them by
  the orders each takes in tmux (`index`, `name`, `time`; `name`, `size`,
  `creation`, `activity`; `time`, `name`, `size`), and `-r` turns the order
  round; a sorted tree opens on the current item.
- **Session groups**, as tmux's: `new-session -t target` makes a session that
  shares the target's windows (or joins the group of that name), named `group-N`
  unless `-s` names it; a window made, killed or moved in one member reaches the
  others, each keeping its own current window, and `swap-window`, `move-window`
  and `link-window` refuse to move one between members. `#{session_group}`,
  `#{session_grouped}`, `#{session_group_size}`, `#{session_group_list}`,
  `#{session_group_attached}`, `#{session_group_attached_list}` and
  `#{session_group_many_attached}`, and `list-sessions` shows `(group name)`.
- **The `c:` format modifier**, as tmux's: `#{c:colour110}` gives the colour's
  RGB as six hex digits (`87afd7`), for `#rrggbb`, `colourN`, the eight colour
  names and their `bright` forms, and `greyN`; X11's colour names are not read
  yet.
- **`capture-pane -e`**, as tmux's: each change of colour or attribute in the
  capture is written as the SGR escape tmux writes for it (with `-C`, as
  `\033`).
- **`choose-tree`, `choose-client` and `choose-buffer` `-N` and `-y`**, as
  tmux's: `-N` opens the picker without its preview, `-y` kills a session with
  `C-x` without asking first.
- **`choose-tree`, `choose-client` and `choose-buffer` templates**, as tmux's: a
  command given after the flags runs for the chosen item, its `%%` the item's
  target (`=session:`, `=session:index.`, the client, or the buffer's name).
- **Copy mode's word and line selection, and `selection-mode`**, as tmux's:
  after `select-word` or `select-line` (or `selection-mode word` / `line`),
  moving the cursor grows the selection by whole words or lines, keeping the
  first one on whichever side the cursor is not.
- **The `pane-border-status` and `pane-border-format` options**, as tmux's: each
  pane gets a status line on its top or bottom border, two cells in, in the
  border style (the active pane's in `pane-active-border-style`), and a pane on
  the window's top or bottom edge gives up a row for it.
- **A client away or out of focus stops sizing windows** (tmxr's, past tmux):
  with several clients of different sizes, a window takes the smallest of those
  in use, and a client whose terminal reports focus out, or that has had no
  input for `client-away-time` seconds (a new server option, 300 by default, 0
  never), gives it up until it is used or focused again. With none in use, all
  count.
- **The `fill-character` window option and a smaller window's edge**, as tmux's:
  on a larger client, a window gets a border along its right and bottom edges
  and the rest is padded with `fill-character` (a dot when empty).
- **The `status-keys` and `message-command-style` options, and tmux's prompt
  keys**: the command prompt takes tmux's emacs keys (`C-b` / `C-f`, `C-d`,
  `C-p` / `C-n`, word moves on `M-b` / `M-f` and `C-Left` / `C-Right` by
  `word-separators`, `C-w` cutting a word that `C-y` puts back before the newest
  buffer, `C-t`, `C-v`), or with `status-keys vi` vi's insert and command modes,
  the command mode drawn in `message-command-style`.
- **The `pane-border-indicators` option**, as tmux's: `arrows` and `both` draw
  arrows on the active pane's borders, pointing at it.
- **The `pane-border-lines` option**, as tmux's: pane borders in `single`,
  `double` or `heavy` lines, `simple` ASCII, `spaces`, or `number`, each border
  cell its pane's index.
- **`copy-mode -s src-pane`**, as tmux's: the target pane enters copy mode
  showing another pane's screen and history, which `refresh-from-pane` reads
  again.
- **`send-keys -R`**, as tmux's: the pane's terminal is reset before any keys
  go: a sequence half received is dropped, the modes and scroll region go back
  to the defaults, and the screen is cleared with the cursor at the top; the
  history stays.
- **The `aggressive-resize` option**, as tmux's: a window is sized only by the
  clients showing it, not every client whose session holds it.
- **The `alternate-screen` option**, as tmux's: off, a program's switches to the
  alternate screen (modes 47, 1047 and 1049) are ignored, so what it draws stays
  on the main screen and in the history.
- **The `window-style` and `window-active-style` options**, as tmux's: the
  colours a pane's cells take where its program sets none, the window's active
  pane taking `window-active-style`'s where it sets one; in copy mode too.
- **`list-keys -a` and `-P`**, as tmux's: with `-N`, `-a` lists unnoted binds
  too (their command for a note) and `-P` gives the text keys follow.
- **`detach-client -E shell-command`**, as tmux's: each client it detaches runs
  the command, with its session's `default-shell`, in its place and prints no
  `[detached]` line. On Unix the client becomes the command; Windows cannot
  replace a running process, so there the client runs it and exits with its
  status.
- **`set-buffer -t` and `load-buffer -t`**, as tmux's: the client whose
  clipboard `-w` sets; one that does not exist is no error.
- **The `history-file` server option**, as tmux's: the prompts' history is read
  from it when the server starts and written to it when the server exits, one
  `type:entry` line each. It takes an absolute path or one starting `~/`; empty,
  the default, keeps no file.
- **The `assume-paste-time` session option**, as tmux's (1 millisecond by
  default): once a key comes that soon after the one before, each further fast
  key is pasted to the pane as it is, past the binds and the prefix, so text
  pasted into a terminal without bracketed paste does not run binds. A pane in a
  mode drops them; 0 turns it off.
- **The `focus-events` server option**, as tmux's, on by default as
  tmux-sensible sets it: off, the client's terminal is not asked for focus
  reports, and a pane made active or a window made current is not told of focus
  (`CSI I` / `CSI O`, `pane-focus-in` / `-out`); attaching, a popup or menu
  opening or closing, and a focus report still are.
- **The `remain-on-exit-format` option and `#{pane_dead_signal}`**, as tmux's: a
  pane `remain-on-exit` keeps gets the format's line written into its screen
  after a linefeed at the bottom (tmux's default reads
  `Pane is dead (status 3, <time>)`), and a pane a signal ended shows its number
  in `#{pane_dead_signal}`. The line is written once the program's output is
  done, and the pane reads nothing after it; an empty format writes nothing.
- **The `status-fg` and `status-bg` options**, as tmux's: a colour other than
  `default` replaces that side of `status-style` (`fg` / `bg` under `[status]`
  in the config).
- **The `status-position` option**, as tmux's: `top` puts the status line, and
  messages and prompts, on the client's first row and the windows under it;
  mouse clicks, `display-panes` labels, pickers and the `S` / `W` places of
  `display-menu` and `display-popup` follow it.
- **The `default-size` option**, as tmux's: the size a detached `new-session`
  makes its windows (`80x24` by default), `-x` or `-y` taking either side.
- **The `status` option**, as tmux's: `set -g status off` drops the status line
  and gives its row to the windows (`status = false` under `[status]` in the
  config); a message or prompt still shows, over the window's last row. tmux's
  `2` to `5` rows are not taken.
- **`command-prompt` asks several prompts**, as tmux's: `-p` and `-I` take
  comma-separated lists (`-l` keeps one prompt, commas and all), each answer
  fills `%1` … `%9` and the next `%%`, and with no `-p` the template, in
  brackets, is the prompt. `-1` takes one character as the answer, `-N` only
  digits (any other key answers), `-F` expands the template as a format first,
  and `-b` is accepted, as tmxr never waits for a prompt.
- **`customize-mode -t`**, as tmux's: the target's session, window and pane
  options are listed first, each edited back at its own scope.
- **The `client-active` hook**, as tmux's: it runs when a client becomes its
  window's latest by typing or resizing there after another client did, and when
  the latest client leaves and the window passes to another; attaching or
  switching makes a client the latest without it.
- **The `pane-set-clipboard` hook**, as tmux's: it runs when a program's copy is
  taken, and when copy mode copies to the clipboard.
- **`capture-pane -C` and `-q`**, as tmux's: `-C` doubles the backslashes in the
  text; `-q` is accepted (in tmux it only quiets `-a`).
- **`display-message -N` and `-C`**, as tmux's: with `-N` a key leaves the
  message up until its time is out; `-C` is accepted, as tmxr never freezes the
  panes behind a message.
- **`source-file -n` and `-F`**, as tmux's: `-n` only checks that the file (else
  the config's own) loads, changing nothing, and `-F` expands the path as a
  format.
- **`send-keys -K` and `-c`**, as tmux's: the keys go to a client (`-c`, else
  the best one) as if typed there, so its prefix and binds act on them.
- **`display-panes -d`, `-N`, `-b` and a template**, as tmux's: `-d` sets how
  long the numbers show (0 until a key), `-N` lets keys go on to the pane while
  they show, the template is the command list a chosen pane runs (`%%` its id;
  `select-pane -t "%%%"` by default), and `a` to `z` choose panes 10 and on.
  `-b` is accepted: tmxr never waits for the overlay.
- **Copy mode's `stop-selection`**, as tmux's: the selection stays where it is
  while the cursor moves on, and `other-end` takes the cursor back to its end,
  which follows the cursor again.
- **Copy mode's `pipe`, `pipe-no-clear`, `pipe-and-cancel`,
  `copy-selection-no-clear` and `copy-pipe-no-clear`**, as tmux's: the `pipe`
  commands hand the selection to a command (else `copy-command`) with no buffer
  or clipboard, and the `-no-clear` ones keep the selection.
- **The `command-error` hook**, as tmux's: it runs once for each command that
  fails as it runs (not one that does not parse), against the command's target.
- **`refresh-client -f` / `-F`** sets a client's flags, as tmux's, and `!flag`
  turns one off (`-f '!ignore-size'`) there and in `attach-session -f` /
  `new-session -f`; turning `ignore-size` on or off resizes the windows at once.
- **`update-environment` is a session option, an array as tmux's**:
  `set -g update-environment 'A B'` replaces it (words split at spaces and
  commas), `-a` adds words at the first free indexes, `update-environment[3]`
  sets one item (`-a` appends to it), `-u update-environment[3]` removes one,
  and `show` lists `update-environment[i] value` lines (an empty array as its
  bare name). A session may have its own, which attaching to it reads; a new
  session reads the global one. It was a config-file value only.
- **The terminal's title** (`set-titles`, `set-titles-string`, as tmux's): on by
  default, the client's terminal shows the title the active pane's program sets,
  or `session:window` when it sets none. Control characters in a title are
  dropped before it reaches the terminal.
- **tmux's notification hooks**: `session-renamed`, `session-window-changed`,
  `window-linked`, `window-unlinked`, `window-renamed` (by hand or automatic),
  `window-pane-changed`, `window-layout-changed`, `window-resized`,
  `pane-mode-changed`, `pane-title-changed`, `client-session-changed`,
  `client-resized` and `pane-died`, fired for the same actions as tmux 3.6's and
  kept with the same options (the window and pane ones with `-wg`).
- **A config file the server could not use is shown to the first client**:
  starting with the defaults because of an error in the file was told only in
  `show-messages`; the first client to attach now sees it as a message too, as
  tmux shows its config errors.
- **More of tmux's format modifiers**: `b:` and `d:` (a path's last part and the
  rest), `s/pattern/replacement/flags:` (regular expression, `\1` groups, `i`),
  `l:` (literal), `n:` (length), `pN:` / `p-N:` (padding), chained with `;` and
  applied in tmux's order (`#{=3;b:path}` cuts the basename), and
  `#{?c1,v1,c2,v2,else}` with any number of conditions.
- **Window list styles, as tmux's**: `window-status-style`,
  `window-status-current-style` (the current window's, unless `default`),
  `window-status-last-style` (added for the last window) and
  `window-status-separator` (between entries), with `status-left-style` and
  `status-right-style` under the two sides; `[status]` takes them as
  `window-style`, `window-current-style`, `window-last-style`,
  `window-separator`, `left-style` and `right-style`. The separator defaults to
  empty, where tmux's is a space, so the list looks as before. Also
  `#{window_last_flag}`.
- **`set-buffer -n`, `unbind-key -q` and `kill-session -C`**, as tmux's: `-n`
  renames a buffer (the newest without `-b`; one already of that name goes),
  `-q` makes a key that is not bound or not known no error, and `-C` clears a
  session's alert flags instead of killing it. `set-buffer` with no data says
  so, and with empty data sets nothing.
- **`display-message -d`, `-c`, `-l` and `-F`**, as tmux's: how long the message
  shows (0 until a key), which client shows it, the text as given without
  expanding it, and the format given as a flag.
- **`exit-empty`, `exit-unattached` and `destroy-unattached`**, as tmux's: the
  server can stay with no sessions (`exit-empty off`) or go once no client is
  attached (`exit-unattached on`), and a session can go once no client is
  attached to it (`destroy-unattached on`, checked when a client attaches,
  detaches or switches, as tmux checks; `keep-last` and `keep-group` act as
  tmux's do for a session in no group).
- **`default-command`**, as tmux's: what a new window or pane runs, by the
  shell, when given no command (empty, the shell itself). A respawned pane keeps
  its own command.
- **`automatic-rename-format`, `monitor-bell` and `remain-on-exit failed`**, as
  tmux's: the format an automatic rename names a window with (tmux's default,
  the active pane's command, or `[tmux]` in a mode), whether a bell flags a
  window, and keeping a pane only when its program failed. `remain-on-exit` is
  `off` / `on` / `failed` now; the config file still takes `true` / `false`.
- **`word-separators` and `wrap-search`**, as tmux's: the characters that end a
  word in copy mode (its word motions, the word under the cursor or mouse), and
  whether a copy-mode search goes round from the other end. Word motions now
  class characters as tmux does, so a non-ASCII symbol like `→` is part of a
  word.
- **`prefix2` and `key-table`**, as tmux's: a second prefix key (`None` by
  default), and the key table a client's keys start in (`root` by default). A
  key not bound in the table a client is in gets a second try in that default
  table, and is not passed to the pane, as tmux does.
- **`clock-mode-style`**, as tmux's: `12`, `24` (the default), `12-with-seconds`
  or `24-with-seconds`, the 12-hour clock with `AM` / `PM` in tmux's big
  letters.
- **`window-size largest` and `smallest`**, as tmux's: a window as wide and as
  tall as the session's widest and tallest clients, or its narrowest and
  shortest, each way.
- **`-P` and `-F` on `new-window`, `split-window`, `new-session` and
  `break-pane`**, as tmux's: print the new window or pane
  (`#{session_name}:#{window_index}.#{pane_index}`) or session
  (`#{session_name}:`), or `-F`'s format for it.
- **Cursor shapes**: a program's `CSI Ps SP q` (vim's bar cursor in insert mode,
  say) reaches the client's terminal for the active pane instead of being
  dropped, and **`cursor-style`**, as tmux's, gives the shape for a pane whose
  program has not asked for one.
- **`prefix-timeout`**, as tmux's: a server option in milliseconds; a key
  pressed longer than that after the prefix (or `switch-client -T prefix`) goes
  to the root table instead (unless it repeats a repeatable binding). 0, the
  default, waits forever.
- **Format variables** `active_window_index`, `last_window_index`,
  `window_start_flag`, `window_end_flag`, `window_active_sessions` and
  `window_active_sessions_list`, `window_linked_sessions` and
  `window_linked_sessions_list`, `window_marked_flag`, `session_marked`,
  `session_many_attached`, `server_sessions`, `history_limit`, `cursor_flag`,
  `keypad_flag`, `keypad_cursor_flag`, `pane_start_command` (the command as
  given, quoted as tmux quotes it), `pane_start_path`, `client_last_session`,
  `client_pid`, `session_attached_list`, `session_path`, `window_active_clients`
  and `window_active_clients_list`, `pane_last`, `session_alert` and
  `session_alerts`, the mouse modes `mouse_standard_flag`, `mouse_button_flag`,
  `mouse_all_flag` and `mouse_sgr_flag`, `cursor_character`, the users `uid`,
  `user`, `client_uid` and `client_user` (on Windows the ids are SIDs),
  `next_session_id`, `config_files` (the TOML file the config was last read
  from, empty for the defaults alone), and the times `start_time`,
  `session_created`, `session_activity`, `session_last_attached` (empty until a
  client attaches), `window_activity`, `client_created`, `client_activity` and
  `pane_dead_time` (when a pane `remain-on-exit` kept died) (seconds since the
  epoch), as tmux's.
- **Layout strings**, as tmux's: `#{window_layout}` and
  `#{window_visible_layout}` write the window's layout as tmux does (checksum
  and all), and `select-layout` takes such a string back, laying its cells over
  the window's panes in order and sizing the window to it.
- **Copy-mode commands `copy-line`, `copy-pipe-line` (and their `-and-cancel`),
  `scroll-top`, `scroll-bottom`, `rectangle-on`, `rectangle-off`, and
  `scroll-down-and-cancel`, `page-down-and-cancel`, `halfpage-down-and-cancel`
  and `cursor-down-and-cancel`**, as tmux's: whole lines copied (a count for
  more), the cursor's line taken to the top or bottom of the view when there is
  room, and copy mode left once a motion down reaches the bottom.
- **Times in formats**, as tmux's: strftime sequences (`%H:%M`, `%d-%b-%y`) in
  `status-left`, `status-right`, the window entries, `set-titles-string` and
  `display-message` show the time now, `T:` turns that on for a value, and the
  `t:` modifier shows a time variable as a date (`#{t:session_created}`), as
  short as its age allows (`t/p`) or by a strftime format (`t/f/%H:%M`).
- **`status-justify`**, as tmux's: the window list after `status-left` (`left`,
  the default), centred between the two sides (`centre`), against `status-right`
  (`right`), or centred on the whole line (`absolute-centre`).
- **Format modifiers `e|op|` and `a:`**, as tmux's: arithmetic and numeric
  comparison (`#{e|+|:#{window_index},1}`, `#{e|/|f|4:7,2}` for decimals) and
  the character for a code (`#{a:65}` is `A`).
- **The `N:`, `C:`, `R:`, `!:` and `!!:` format modifiers**, as tmux's:
  `#{N:name}` (or `N/w`) is 1 when a window of the session is called `name`,
  `#{N/s:name}` when a session is; `#{C:text}` is the number of the first line
  on the pane's screen holding `text` (a glob, `C/r` a regular expression, `i`
  ignoring case), 0 for none; `#{R:text,n}` repeats `text` n times; `#{!:#{x}}`
  / `#{!!:#{x}}` are 1 when x is false / true.
- **Format loops**, as tmux's: `#{S:fmt}`, `#{W:fmt}`, `#{P:fmt}` and `#{L:fmt}`
  expand `fmt` for each session, window of the session, pane of the window or
  client; `S`, `W` and `P` take a second format after a comma for the current
  one (`#{W:#I ,*#I }`), `/n` sorts by name, `/t` by activity and `/r` reverses,
  and `#{loop_last_flag}` is 1 for the last item.
- **`split-window -p`**, tmux's older percentage (`-p 30` is `-l 30%`), and
  **`join-pane -f` / `move-pane -f`**, the pane spanning the whole window as
  `split-window -f` does.
- **`confirm-before -c`, `-y`, `-b` and `-t`**, as tmux's: `-c` picks the key
  that confirms (the prompt shows it), `-y` makes Enter confirm, `-t` names the
  client to ask, and `-b` is accepted (tmxr's prompt never holds up the commands
  after it). Only the confirm key itself confirms now, not its capital (`Y`), as
  in tmux.
- **`~` and `{marked}` targets**, as tmux's: the marked pane (`select-pane -m`),
  its window and its session, wherever a target is taken.
- **`new-window -k` and `-S`**, as tmux's: `-k` replaces a window already at the
  target index, and `-S` with `-n` (and no index) selects a window of that name
  if there is one instead of making another.
- **`-Z` on `last-pane`, `rotate-window`, `swap-pane` and `split-window`**, as
  tmux's: a zoomed window stays zoomed, on the pane that is active after
  (`split-window -Z` zooms the new pane whether the window was zoomed or not).
- **`select-pane -d` / `-e` and `last-pane -d` / `-e`**, as tmux's: a pane's
  input off (no keys, pastes or mouse reach its program, nor its synchronized
  siblings through it) and back on, shown by `#{pane_input_off}`.
- **`send-keys -H`**, each key a byte in hex (`send-keys -H 1b 5b 41`), and
  **`-N` for keys**, sending them that many times; both as tmux's (`-N` worked
  only with `-X` before).
- **`capture-pane -S` / `-E`, `-N` and `-b`**, as tmux's: the lines to capture,
  0 being the screen's first row, negative ones in the history and `-` either
  end (`capture-pane -p -S -` prints the whole history), formats expanded
  (`-S -#{history_size}`); `-N` keeps trailing blanks and `-b` names the buffer.
- **`switch-client -t session:window.pane` (and `attach-session -t`), `-Z` and
  `-r`**, as tmux's: the window and pane named become the session's current ones
  (`-Z` keeping a zoomed window zoomed), and `-r` toggles the client read-only.
- **`switch-client -c target-client`**, and from a command client (a script,
  `run-shell`) without `-c` it acts on the attached client used most recently,
  as tmux's, where it failed with "no current client".
- **`allow-rename`**, as tmux's: on, a program names its window with
  `ESC k name ESC \` (and stops automatic renaming; an empty name gives it
  back). Off by default; either way the string is no longer printed. On Windows
  this needs the bundled ConPTY, as passthrough does.
- **`allow-set-title`**, as tmux's: off, a program's OSC 0 / 2 no longer titles
  its pane (`select-pane -T` still does); on by default.
- **`#{client_flags}` and `#{client_readonly}`**: the client's `attached`,
  `focused`, `ignore-size` and `read-only` flags, in tmux's order, and whether
  it is read-only. A client is focused from attaching until its terminal reports
  focus out, as tmux's.
- **Focus reports reach panes**: a program that asks (mode 1004) gets `CSI I`
  when its pane becomes the focused one (the active pane of a window a focused
  client shows) and `CSI O` when it stops, as tmux sends them, so editors see
  focus come and go. `pane-focus-in`, `pane-focus-out`, `client-focus-in` and
  `client-focus-out` hooks fire.

### Changed

- **A click on the status line runs `switch-client -t =`**, tmux's default
  `MouseDown1Status`, instead of `select-window -t =`: a window still selects
  it, and a session range now switches to its session.
- **Windows: one process snapshot a refresh for every pane**, where naming each
  pane's foreground command took two snapshots of every process a pane (about 5
  ms each), on the server's thread.
- **`source-file` applies a file over what is running, as tmux's**: what the
  file sets (options, user options, binds, hooks) takes its value, and
  everything else keeps its own, so a `set -g`, `bind` or `set-hook` made at run
  time survives `prefix R`. It used to replace the whole config, dropping them.
  A file setting an option to its default value still sets it. Sourcing a file
  no longer makes it the config `prefix R` reloads: that stays the file the
  server started with, as in tmux.
- **Pane output no longer redraws the status line**, as in tmux: the status line
  is expanded on its `status-interval` timer and on the events that change it (a
  window renamed, flagged, added or selected, a key table, a message, a title),
  and a frame drawn only for a pane's output shows it as last drawn. A format
  that changes with nothing else happening (a clock in a session with
  `status-interval 0`) shows the change at the next of those.
- **A pane given no command runs its shell as a login shell** (Unix), as tmux's
  does: `-` and the shell's name as `argv[0]`, and `SHELL` set to it, so the
  shell reads `~/.profile`, `~/.bash_profile` or `~/.zprofile` as it would in
  tmux. A pane given a command, and a popup, run it as before. On macOS the
  login profile's `path_helper` puts the system's directories first in `PATH`,
  as it does in tmux; set `default-command` to the shell to start panes as
  before.
- **A `{ … }` block is kept as tmux keeps it**: its commands printed back by
  their full names and requoted, a nested block in braces, `;;` between its
  lines (`set @z { display -p A }` shows `display-message -p A`, as tmux's). A
  block that does not parse is kept as written.
- **`show-hooks` and `show-options -H` list hooks as tmux's**: in tmux's order,
  a global table every hook (the unset ones as a bare name), each command
  printed re-parsed (`display-message hi` for `display hi`).
- **Format syntax errors end the expansion, as tmux's**: a comparison, `m:` or
  `R:` without its comma (`A#{==:a}B`) now stops the format there (`A`), where
  it compared against an empty side; a comparison's right side is all the text
  after its first comma, and `&&:` / `||:` take any number of parts.
- **`command-prompt -i` runs its template as tmux's**: once as it opens, then
  after every edit, the text prefixed `=`, or `-` / `+` after `C-r` / `C-s`
  (which on an empty input bring back the `-I` text, the prompt opening empty);
  Enter runs nothing more. `search-backward-incremental` and
  `search-forward-incremental` read the prefix for their direction and search
  again from where they started when the text changes. A copy command that takes
  no flags is skipped when its first argument looks like one, as tmux's.
- **`list-keys` prints commands as tmux does**: full command names, flags
  grouped and quoted as tmux's, commands joined by `\;`.
- **`window-size` is `smallest` by default**, so every client sees the whole
  window; it was `latest`.
- **`C-u` clears the whole command prompt**, as tmux's, not only what is before
  the cursor.
- **Two panes colour half their shared border**, as tmux's default
  `pane-border-indicators colour`: only the half nearer the active pane takes
  `pane-active-border-style`. `pane-border-lines number` gives a border cell the
  index of the pane tmux gives it, looking from the active pane.
- **A window is sized by every client whose session holds it**, as tmux's
  `recalculate_size`: one linked into several sessions takes all their clients
  into account, not only one session's; `window-size latest` takes the window's
  latest client when more than one has it.
- **`list-keys` is laid out and ordered as tmux's**: keys in tmux's key-code
  order (characters, then special keys, then `M-`, `C-`, `C-M-` …), `bind-key`
  lines padded to the widest table and key with a `-r` column, and `-N` the root
  table then the prefix table, each key after the prefix key. A key nothing
  binds is an error (`unknown key: F5`), as is a table that does not exist.
- **`set-buffer -w` and `load-buffer -w` go to one client**, as tmux's: the OSC
  52 copy reaches the command's client (from a shell, the most recently used
  one) or `-t`'s, where it reached every attached client.
- **A dead pane's line is part of the pane**, as tmux's: it scrolls the pane up
  a row and stays in its history and `capture-pane`, where it used to be drawn
  over the last row. A pane a signal ended has an empty `#{pane_dead_status}`,
  not `1`.
- **`display-message` from a shell shows on a client**, as tmux's: with no `-c`
  or `-p` it takes the most recently used attached client and prints nothing,
  and with no client attached it shows nowhere; it used to print the text.
- **A menu may cover the status line**, as tmux's: `display-menu` is kept inside
  the whole client, not the rows above the status line.
- **A detached `new-session` is sized as tmux's**: `default-size` (80x24), not
  the terminal it was typed in, with `-x` and `-y` each taking one side (`-` the
  terminal's); an attaching one takes its terminal's size, `-x` / `-y` aside,
  and with `-x` or `-y` the session keeps its size as its own `default-size`.
  Sessions `resurrect` restores get `default-size` too.
- **Copy mode's `search-forward` / `search-backward` take a regular
  expression**, as tmux's: a search holding one of `^$*+()?[].\` is an extended
  regular expression (so the `/` and `?` prompts' searches are), one without is
  text; the new `search-forward-text` / `search-backward-text` always search for
  the text itself, and `search-again` repeats the kind of search it follows.
- **`tmxr_term::localtime::hour_minute` is
  `tmxr_command::localtime::hour_minute_second`**: the module moved to the
  format crate, which formats times, and the function returns the second too,
  for clock mode's clocks with seconds.
- **Pane targets `{left}`, `{right}`, `{top}` and `{bottom}` mean the pane at
  that edge of the window, as tmux's**: `{left}` and `{right}` were the
  neighbouring pane, which is now `{left-of}` / `{right-of}` / `{up-of}` /
  `{down-of}`; `{up}` and `{down}` are gone, as tmux has neither. The corners
  (`{top-left}` and the like) and the bare words (`bottom-right`) work too, as
  do `+N` / `-N` from the current pane and a window's `{next}` / `{previous}`.
- **`tmxr_proto::socket::format_tmxr_env` takes the session as an `Option`, and
  `parse_tmxr_env` returns it as one**: a job run with no session gets
  `TMXR=path,pid,-1`, as tmux writes `TMUX`.

### Fixed

- **A server nothing reaches no longer runs for ever**: one started for a client
  that gave up waiting for it (a slow start under load), or by a `start-server`
  that nothing followed, has no session and no client, and now goes after 15 s
  (with `exit-empty`, as tmux's server goes when it has no sessions).

- **Binds of the root table run in copy mode** when copy mode's table has none
  for the key or mouse event, as tmux's do: a `bind -n` key, the right-click
  menu (with its "Go To Top" and "Go To Bottom" items) and anything else bound
  only there did nothing in copy mode.
- **A tapped or quick right click keeps the pane menu open**, as tmux's: its
  release, read with the press, closed the menu the press had just opened, so a
  touchpad tap showed no menu. Input the terminal sends together is now taken
  together, as tmux takes one read: a menu, popup or `display-panes` open when
  it arrives takes it, and one opened by an event in it does not see the rest.
- **A comment in a command string spanning lines ended the whole string**: the
  commands on the lines after a `#` comment were dropped; a comment now runs to
  the end of its line, as in tmux.
- **The clipboard helper sleeps while it holds a copy** (Linux): hjkl-clipboard
  0.43.4, which tmxr now builds with, no longer polls the Wayland socket or the
  X11 connection every 50 ms; measured on Hyprland, 19.9 wakeups a second while
  holding a copy before, 0.0 after.
- **A window's new name or flag shows in every session listing it**: a window
  linked into another session, where it was not the current window, kept its old
  name and activity or bell flag in that session's window list until something
  else redrew it.
- **`#{pane_current_command}` names a program as soon as it starts** (Linux,
  macOS): it read the command tmxr keeps for automatic renames, refreshed once
  per `status-interval`, so a script asking just after starting a program (a key
  binding checking for vim) got the shell's name for up to 5 seconds. It is now
  read when asked, as tmux does. Windows still reads the kept copy, as a lookup
  there snapshots every process.
- **A pane printing fast costs about a quarter of the CPU it did**: each line
  that scrolled into history cost the screen emulator (the `vt100` crate) an
  allocation, a reallocation and a comparison per cell. tmxr now builds against
  a `vt100` with that fixed (offered upstream as doy/vt100-rust#47). On a
  laptop, the server's CPU for a pane printing `seq 1 2000000` went from about 2
  s to about 0.55 s, where tmux 3.8 spends about 0.6 s.
- **A pane's history takes about a tenth of the memory**: with 50000 lines of
  history the server held about 193 MiB, and entering copy mode once took it to
  about 600 MiB for good; now about 20 MiB, and about 30 MiB after copy mode,
  where tmux 3.8 holds about 23 MiB. The `vt100` tmxr builds against keeps a
  line of history only as long as its text (doy/vt100-rust#47) and narrows a
  line again once scrolled past (#49).
- **Copy mode starts about sixty times faster on a long history**: entering it
  copies the pane's history, which on a pane with 50000 lines took about 330 ms
  of the server's CPU, every client waiting meanwhile; now about 5 ms, where
  tmux 3.8 takes 4. The copy reads each line of history straight from the
  `vt100` tmxr builds against (doy/vt100-rust#50) instead of scrolling the pane
  through it a cell at a time, and keeps a line's cells only up to the last that
  is not blank.
- **`capture-pane` reads only the lines it prints**: it copied the pane's whole
  history first, so a capture of the screen took about 370 ms of the server's
  CPU on a pane with 50000 lines of history, and a script capturing in a loop
  kept the server busy. Now about 1 ms.
- **Command lines split as tmux's do** (found by new property tests): only
  spaces and tabs part words, where tmxr also split on Unicode's other spaces (a
  no-break space in a name); a line break ends a command as `;` does, where tmxr
  read it as a space, so a multi-line command string runs each line; `$0` and
  `$1x` stay as written, as a variable name starts with a letter or `_`.
- **Quoted words read back as they were**: a word starting with `{` (a session
  named `{x` from the session picker) is quoted instead of opening a block, and
  `show-options` writes a NUL in a value as `\000`, which reads back, where `\0`
  did not.
- **An idle tmxr no longer wakes the CPU several times a second** (the client on
  Linux and macOS, the server everywhere): the client's input thread polled the
  terminal every 50 ms to see whether to pause for a lock command, and the
  server ticked every 250 ms. The client now waits for input, a pause waking it,
  and the server sleeps until its next timed duty (the status line's
  `status-interval`, a message's expiry and the like), checking panes' commands
  for automatic renames in the same wakeup as a status redraw. Measured on a
  laptop, an attached, idle session went from about 25 wakeups a second to about
  1, which matters on battery.
- **Copies reach the desktop the copying client is on** (Linux and the BSDs):
  the local clipboard was set with the server's own display, so a server started
  from a TTY, or left running across a logout or a compositor restart, copied
  only through OSC 52. A copy now takes the client's `WAYLAND_DISPLAY` /
  `DISPLAY`, and a `tmxr __clipboard` helper holds it until the next copy. The
  SSH check follows the client too: a client over SSH gets OSC 52 alone, a local
  one the desktop clipboard, whichever way the server was started. On Linux the
  helper sleeps until the server is gone (the kernel tells it), costing no
  wakeups of its own.
- **A program's own tab stops are kept**: HTS (`ESC H`) sets one and TBC
  (`CSI g`) clears them, and tabs and back tabs move by them, as tmux's, where
  tmxr kept fixed stops every 8 columns. A width change, `ESC c` and
  `send-keys -R` put back the defaults.
- **The scroll region is kept as tmux keeps it**: inserting or deleting lines
  (`CSI L` / `CSI M`) with the cursor outside it now moves the rows from the
  cursor to the bottom, where it did nothing; a region set on one screen is kept
  across a switch to the alternate screen and back; and a region of fewer than
  two rows is ignored, where it reset the region and moved the cursor.
- **A terminal that reports a size of 0 is taken as 80x24**, as tmux takes it,
  where tmxr made it a window of one cell (a pty nobody sized, some CI runners).
- **A pane one row tall no longer takes the server down**: text that wrapped in
  it made the terminal emulator (`vt100`, now 0.18) panic, and the server with
  it, in release builds too.
- **A pane made taller gets back the rows a shrink pushed into its history**, as
  tmux's does, where tmxr added blank rows at the bottom: a split then closed
  leaves the screen as it was.
- **Keys typed faster than the client reads them all reach the pane** (Linux and
  macOS): once a read of the terminal filled crossterm's buffer, the rest of the
  input waited for the next key press, so a burst of more than 1024 bytes (a
  large unbracketed paste) arrived cut short.
- **A resize made as a key arrives reaches the server** (Linux and macOS): the
  client's terminal reader (crossterm, patched) dropped a SIGWINCH that became
  ready in the same wakeup as input, so the window kept the old size until the
  next resize. A tiling window manager (Hyprland) hits this when closing a
  window grows and focuses its neighbour: the terminal's focus report comes with
  the resize.
- **btop draws its boxes in place**: a pane now takes the cursor sequences tmux
  takes and its emulator (`vt100`) ignored, so a program using them no longer
  draws everything as one run of text. HVP (`CSI row;col f`, btop's cursor move)
  and HPA (`` CSI col ` ``) move the cursor, `CSI s` / `CSI u` save and restore
  it, REP (`CSI n b`) repeats the character just printed and CBT (`CSI n Z`)
  moves back tab stops, each as tmux 3.8 draws them.
- **`load-buffer -` and replies past 16 MiB go whole**: the client's standard
  input and a command's output are sent in pieces, where input that large failed
  on the client and a reply that large (`show-buffer` of a big buffer) came back
  as an error.
- **`assume-paste-time` counts a mouse event as input and is kept per session**,
  as tmux's: a key right after a click (or attaching) is timed from it,
  whichever of the session's clients it came from, where it was timed from the
  same client's key before.
- **The first status line is drawn from `status-format[0]` always**, as tmux's:
  `align=`, `fill=`, `list=` and ranges in `status-left`, `status-right` and the
  window formats now take effect there, where tmxr drew that line by its own
  rules unless `status-format[0]` was changed; `pane-border-format` is laid out
  the same way, over the border line.
- **`=` and `p` take their count from a format, and `=` cuts around styles**, as
  tmux's: `#{=/#{status-left-length}:status-left}` expands the length, where it
  stayed as text, and a `#[…]` style in the value takes no room in the count.
- **Resurrect restores an empty pane empty** (`split-window -I`), with no
  program, where it came back running the shell.
- **`list-keys` prints a bind's `{ … }` blocks in braces**, as tmux's, where it
  printed them as quoted strings; `show-hooks` prints a hook's commands joined
  by `;`, as tmux's, and takes a hook's name (or `name[i]`) to show that hook
  alone.
- **A status-format list too long for its room is cut as tmux's**: around its
  focused item (`#[list=focus]`), with its `<` / `>` markers, the text after it
  (`#[nolist]`) beside it; the parts are trimmed in tmux's order and the centre
  placed as tmux places it. A list given no alignment is not drawn, as tmux's.
- **`extended-keys off` ignores a program's request for extended keys**, as
  tmux's (xterm modifyOtherKeys, `CSI > 4 ; n m`), where tmxr honoured it; a
  level asked for before stays. The kitty keyboard protocol, which tmux does not
  have, is not affected. `#{pane_key_mode}` shows the level, as tmux's (`VT10x`,
  `Ext 1`, `Ext 2`; a pane started under `always` has `Ext 1`).
- **A session remembers every window visited, as tmux's stack**: killing the
  current window goes back to the one before it and `last-window` still has the
  one before that, where it said `no last window`; with none, the previous index
  is taken (wrapping to the highest), as tmux's, not the next.
  `#{session_stack}` and `#{window_stack_index}` show the stack.
- **The Homebrew formula loads on Homebrew 7.** Homebrew now loads every formula
  in a tap for each OS and architecture when it taps it, and this one only had
  its URLs under `on_macos`, so `brew tap kryptic-sh/tap` failed with "invalid
  syntax in tap" and no kryptic-sh tool could be installed. The URLs moved out
  of `on_macos` and `depends_on :macos` keeps the formula macOS-only.
- **The status line draws runs of `#` as tmux's**: `##` is one `#`, and `##[` a
  literal `#[` rather than a style, so a window named `a##b` shows `a#b`.
  `#{window_flags}` escapes the activity flag as `##`, as tmux's, and
  `#{window_raw_flags}` is added for the flags as they are.
- **A command run from a shell expands `client_*` for the best client**, as
  tmux's: `display-message`, `set -F` and the other formats a command expands
  took no client, so `#{client_flags}` or `#{client_session}` came out empty.
- **`#{client_flags}` ends with `UTF-8`**, as tmux's does for a UTF-8 client.
- **Copy mode's word moves and `select-word` take wide characters as tmux's**: a
  wide character's second cell counts as part of the word, where it split the
  word as a blank (`select-word` on `日本語xy` took one character).
- **`select-word` takes a word across a wrapped line**, as tmux's: the whole
  word, where it took only the part on the cursor's row.
- **Paste buffers as tmux's**: `#{buffer_sample}` is the first 200 bytes with
  control characters escaped (`\n`, `\t`, octal), cut with `...`, where it was
  50 characters with newlines as spaces; and setting a named buffer that exists
  makes it the newest, where it kept its place in the list.
- **A `default` status part style keeps the status line's colours**, as tmux's:
  `status-left-style`, `status-right-style` and `window-status-style` set to
  `default` drew their part in the terminal's colours instead of
  `status-style`'s.
- **Mouse modes as tmux's**: a program's `ESC [ ? 9 h` (X10) is ignored,
  resetting any of modes 1000 to 1003 clears the one set, and the UTF-8 (1005)
  and SGR (1006) encodings are kept apart, SGR winning for the events sent;
  `ESC c` clears them. `#{mouse_utf8_flag}` is added.
- **The alternate screen keeps the cursor where it was**, as tmux's: a program
  switching with `ESC [ ? 1049 h` now prints where its cursor stood, not at the
  top left; mode 1047 switches screens (it was ignored) and 47 clears the
  alternate screen as tmux's do, and switching off with 47 or 1047 leaves the
  cursor where it got to.
- **A window made from a shell has a latest client**, as tmux's: `new-window`
  and `break-pane` run from a shell give it the best attached client, so typing
  in it does not run `client-active` as if a client had just come to it.
- **`\;` on the command line**: an argument ending in `\;` is a literal `;`, and
  one ending in a bare `;` ends its command, as tmux's
  `cmd_parse_from_arguments`; `bind-key x cmd1 \; cmd2` binds both commands,
  where tmxr bound one broken command.
- **`send-keys -M` in a panned view** sent the mouse's place in the client, not
  in the window, to a program in a window larger than its client.
- **Templates are filled as tmux's** (`command-prompt`, `display-panes`): an
  answer goes into every `%N` of its number and only the next `%%`, and a `%`
  after either (`%1%`, `%%%`) escapes `"`, `\`, `$`, `;` and `~` in it.
- **`choose-tree -t` and `find-window -t` start from their target**, as tmux's:
  its session (and window) is the current one the picker marks and lists first,
  where `-t` was accepted and ignored.
- **A program's clipboard copy (OSC 52) is taken as tmux's**: only with
  `set-clipboard on` (`external`, tmux's default, leaves programs' copies
  alone), and it also becomes a paste buffer.
- **`run-shell` shows a command's output as tmux's**: its error output only with
  the new `-E`, a line saying how it failed (`'cmd' returned 3`,
  `'cmd' terminated by signal 9`) whenever it did, not only when it printed
  nothing, and a command client exits with the command's code (128 and the
  signal for a signal).
- **Copy mode's cursor moves across lines as tmux's**: `end-of-line` puts the
  cursor one past the last character, `cursor-right` there goes on to the next
  line and `cursor-left` at a line's start to the previous one's end, and up,
  down and the page moves remember the column, putting the cursor at a shorter
  line's end and back again (tmux's `lastcx`).
- **Copy mode's copy commands take tmux's arguments**: `copy-selection`,
  `copy-line` and `copy-end-of-line` take a prefix for the buffer's name
  (`copy-selection mine` makes `mine0`, numbered as tmux's buffers are), as does
  `copy-pipe` after its command; `-P` adds no buffer and `-C` sets no clipboard;
  and the prefix and copy-pipe's command are expanded as formats. Plain
  `append-selection` appends and clears the selection, staying in copy mode.
- **Copy mode's rectangle is the mode's, as tmux's**: toggled on, it holds for
  the next `begin-selection` and past `clear-selection`, until it is toggled off
  or a line or word is selected; and `select-line` puts the cursor at the line's
  end.
- **The `E`, `T`, `q` and `m` format modifiers chain with others** by `;`, as
  tmux's (`#{E;=5:@f}`, `#{q;=3:@x}`, `#{=1;m:a*,abc}`), where such a chain
  expanded to nothing; and `q` quotes only a variable's value, so `#{q:#{@x}}`
  is no longer quoted, as in tmux.
- **Copy mode's `page-up` / `page-down`** move `rows - 2` lines, as tmux's, not
  a whole screen, and at the top or bottom of the history they move the cursor
  on by the page as tmux's do.
- **A program that reads nothing no longer freezes the server.** Input for a
  pane (keys, pastes) was written on the server's own thread, so pasting into a
  raw-mode program that was not reading stopped every session and command (seen
  on Linux); each pane now has a writer thread.
- **A client that fell behind** (its frames dropped while it was not reading) is
  repainted on the server's next pass instead of waiting for another event; with
  `status-interval 0` it stayed stale until then.
- **`set-environment -h` / `show-environment -h`** were accepted and ignored;
  `-h` now sets a hidden variable, left out of new panes and jobs and shown only
  by `show-environment -h`, as tmux's.
- **`select-layout -o`** was accepted and ignored; it now goes back to the
  layout before the last `select-layout`, as tmux's (its cells to the panes in
  order, the last cells dropped when there are fewer panes).
- **`even-horizontal` / `even-vertical`, and the other panes of the `main-*`
  layouts**, give the spare cells to the first panes, as tmux's (30 rows for two
  panes are 15 and 14, not 14 and 15).
- **`source-file -q`** was accepted and ignored; a missing file is now no error
  with it, as tmux's. And a file that does not load no longer becomes the config
  to reload: a plain `source-file` after it reloads the old one.
- **`resize-pane -x` / `-y`** were accepted and ignored; they now set the pane's
  width or height, in cells or as a percentage of the window's (`-x 25%`), as
  tmux's `layout_resize_pane_to`.
- **`split-window -f`** was accepted and ignored; the new pane now spans the
  whole window (full width or height, sized against it), first or last in the
  pane list, as tmux's.
- **`confirm-before` and `command-prompt` from a script** (a command client) ask
  the attached client used most recently instead of failing with "no current
  client", their prompts show at once rather than at the next status-line
  redraw, and `command-prompt -t` names the client, as tmux's.
- **The active pane after `rotate-window` and `swap-pane`** is tmux's: the pane
  after the active one in the turned list (before it with `-D`), and for
  `swap-pane` the target pane (each window's arriving pane across windows); both
  unzoom a zoomed window unless `-Z`.
- **`respawn-window -t` respawns the window named**: it took the window's index
  for its id, so on a window whose index and id differ it failed with "no
  window" or respawned another window.
- **`display-time 0` keeps a message until a key is pressed**, as tmux's; the
  message went at once.
- **A reply too large to send is an error**: a command whose output was over the
  protocol's 16 MiB frame (`show-buffer` of a huge buffer) left its client
  waiting for good, as the server's writer stopped; it now gets an error saying
  the reply was over the limit, and the connection carries on.
- **A pane id names its window and session**, as tmux's: `kill-window -t %3` and
  `rename-window -t $TMXR_PANE` failed with "can't find window", and a session
  target now takes a window or pane id too (`list-windows -t %3`).
- **`copy-pipe` with a command that writes before it reads, or reads only part
  of its input**: the selection was written whole before the command's error
  output was read, so a command filling that output first never got the rest and
  never finished; and one that stopped reading early (`head -1`) was logged as a
  failure. The input now goes in alongside, and a command that stops reading is
  not a failure.
- **A pane kept by `remain-on-exit` fires `pane-died`, not `pane-exited`**, as
  tmux's; `pane-exited` is for a pane that goes away.
- **`capture-pane` gives one line per row, as tmux's**: a wrapped line came out
  joined and trailing blank rows were dropped; now each row is a line, blank
  ones kept and trailing spaces dropped, and `-J` joins wrapped rows and keeps
  trailing spaces.
- **A pane's kitty keyboard flag stack is capped**: a program pushing flags
  (`CSI > n u`) without end grew the server's memory; a push to a full stack now
  drops the oldest entry, as the kitty protocol asks.
- **The paste buffer limit drops only automatic buffers**, as tmux's: a buffer
  named with `-b` was dropped like any other once 50 were kept; now only the
  oldest `bufferN` makes way, and named buffers stay until deleted. A buffer set
  by name (`set-buffer -b buffer3`) counts as named from then on, as in tmux.
- **A `#[` style with no `]` ends the text there**, as tmux stops drawing: the
  status line showed the text before it twice (`ab#[fg` drew `abab#[fg`).
- **`run-shell`, `if-shell`, `copy-pipe` and `pipe-pane` commands run in their
  session's environment, with `TMXR`**, as tmux's jobs do: they had only the
  server's own environment, so a `tmxr` command in one talked to the default
  server instead of the one running it, and `set-environment` did not reach
  them. A `run-shell -t` job takes its target's session.
- **An environment variable that is not valid Unicode no longer crashes tmxr**:
  the client's hello and `show-environment -g` read the environment with
  `std::env::vars`, which panics on one, ending the client or the whole server;
  such variables are left out now (panes still inherit them).
- **`move-window -a` / `-b` and `link-window -a` / `-b`** put the window after
  (or before) the target and move the later windows up, as tmux's
  `winlink_shuffle_up`; `move-window` refused both flags, `link-window -a` took
  the next free index, and `-b` did not exist. `new-window -a` moves the later
  windows up too, and takes `-b`. A destination like `-t session:name` now finds
  the window of that name; it was read as no index at all.
- **`-t =name` finds only that exact name**, as tmux's: `has-session -t =foo`
  found a session `foobar` by its prefix, and `-t session:=window` found no
  window at all. A session or window name may also be an `fnmatch` pattern
  (`-t 'f*r'`) when no name starts with it, as in tmux.
- **A title holding `;` reaches the pane**: a program's OSC 0 / 2 title with a
  semicolon in it (`vim; a.rs`) was dropped, leaving the old `#{pane_title}`;
  everything after the first `;` is the title now, as xterm reads it.

## [0.9.0] - 2026-10-17

### Changed

- **Pickers open in normal mode**: in the session, window, buffer, client,
  `find-window` and `customize-mode` pickers, `j` / `k` move (as do the arrows
  and `C-n` / `C-p`), `Enter` picks and `q` or `Escape` closes. `i`, `I`, `a`,
  `A` or `/` start typing to filter, and `Escape` goes back to normal mode,
  keeping the query. Letters typed straight away no longer filter, and `Escape`
  while typing no longer closes the picker.

## [0.8.0] - 2026-10-17

### Added

- **`show-options -H`** adds the hooks to a list of options, as tmux's:
  `name[index] command` for each hook set at that scope, `-A` the inherited ones
  too, marked `*`. The global hooks show where tmux keeps them: `pane-exited`
  with `-wg`, the rest with `-g`.
- **`attach-session -f ignore-size`** (and `new-session -f`), as tmux's: the
  client's size sizes no window while a client without the flag is attached.

### Changed

- **Backslash escapes are read as tmux reads them** in commands, binds, hooks
  and imported tmux.conf lines: outside single quotes `\n`, `\t`, `\e`, `\s` and
  the other C escapes, `\ooo` octal and `\uXXXX` / `\UXXXXXXXX` give the
  character, and any other `\x` gives `x`, inside double quotes too (`"\q"` was
  kept as `\q`). A bad octal or `\u` escape, or a trailing backslash, is now an
  error, as in tmux.
- **`show-options` quotes values as tmux's** (`args_escape`): `@x "a b"`, not
  `@x 'a b'`, with tmux's escapes (`\t`, `\033`, `\~`, `\$`), and only for the
  options tmux types as strings, so a colour shows as `#ff0000` and the prefix
  as `C-a`. Window options in the global list and in `customize-mode` were
  printed unquoted, so a format with a space or a leading `#` did not read back;
  they are quoted now too. `set-option -a` appends to `default-shell`, a string
  in tmux, and no longer to `prefix` or the `*-colour` options.
- **A new session marks the `update-environment` variables its client lacks
  removed**, as tmux's (`show-environment` lists `-DISPLAY`), so its panes do
  not inherit the server's value. A session made by a key's command (`prefix :`
  then `new-session`) now takes the variables of the client the key came from;
  it took none.
- **Each client's status line keeps its own session's `status-interval`**, as
  tmux's: a session set to 60 no longer redraws every second because another is
  set to 1, and `status-interval 0` stops the timed redraws (it redrew each
  second). Panes' commands and automatic window names still refresh at the
  shortest interval, at least each second.
- **`set -g @x` and `set -wg @x` are two options**, as tmux's global session and
  global window options: `show -g @x` and `show -wg @x` each show their own, a
  window inherits the `-wg` one (`show -wA`), and a format finds the pane's, the
  window's, the global window one, the session's, then the global session one.
  They were one table, which `-wg` overwrote.
- **Alerts flag each session's link to a window**, as tmux's winlinks: a window
  linked into two sessions and in sight in one gets its bell, activity or
  silence flag in the other, where no flag showed. `display-message -t` expands
  in the target's session, so `display -p -t other:5 '#{window_flags}'` shows
  that session's link.

## [0.7.0] - 2026-10-14

### Added

- **Session options per session, as tmux's**: a session option set without `-g`
  (`set -t work status-left "W "`, `set prefix C-a`) is the target session's
  own, over the global value, for every session option tmxr has: `prefix`,
  `mouse`, `base-index`, `renumber-windows`, `history-limit`, the `status-*`
  options, `message-style`, `display-time`, `display-panes-*`, `repeat-time`,
  `default-shell`, `lock-command`, `lock-after-time` and the alert options. `-u`
  gives one back, and `show-options -t session` lists a session's own values
  (`-A` the inherited ones too, marked `*`). `display-panes-colour`,
  `display-panes-active-colour` and `display-panes-time` can now be set at run
  time.
- **`set-option -q` and `show-options -q`**: an unknown option (or an unset user
  option) is no error. `set-option -o` works for session options too.
- **`show-options -s`** lists the server options.
- **`detach-client -P`, `attach-session -x` and `new-session -X`**, as tmux's:
  the detached clients send their parent process (the shell they ran from)
  SIGHUP, which usually closes their terminal. A Windows client has no SIGHUP,
  so these are refused for one, detaching nobody.
- **`tmxr --import-tmux-conf FILE`** prints a tmux.conf as a tmxr config file:
  its global options (typed as tmxr's, `status-left` under `[status]`), binds,
  unbinds and `set-hook -g` hooks, with the lines it leaves out (plugins,
  `run-shell`, options tmxr does not have) listed at the top with why.
- **`update-environment` entries are patterns**, as tmux's: `SSH_*` takes every
  variable it matches (`*`, `?` and `[...]`, as `fnmatch`).
- **`load-buffer -`** reads the buffer from the command's standard input, as
  tmux's (`xclip -o | tmxr loadb -`). The client sends its input to the server,
  so this needs protocol 5: a running server from an older tmxr must be
  restarted (`tmxr kill-server`).
- **A 16-colour fallback**: `rgb-colour 16` sends only the 16 ANSI colours (RGB
  and 256-colour styles mapped to the nearest, by tmux's `colour_256to16`
  table), and `rgb-colour auto` uses it for a client whose `TERM` has no 256
  colours (`xterm`, `linux`, `screen`), as tmux does.
- **`attach-session -c`, `-E` and `-f read-only`, and `new-session -D`, `-E` and
  `-f`**, as tmux's: `-c` sets the session's working directory, `-E` leaves its
  environment alone, `-f read-only` attaches read-only (as `-r`; tmux's other
  client flags are refused), and `new-session -A -D` detaches the session's
  other clients as `attach-session -d` does.

### Changed

- **Breaking: the client-server protocol is now 5** (for `load-buffer -` and
  `detach-client -P`): after upgrading, a server still running from 0.6 must be
  restarted (`tmxr kill-server`); the client says so if it meets one.
- **Attaching updates the session's environment**, as tmux's: the
  `update-environment` variables of a client that attaches (`attach-session`,
  `new-session -A`) or switches to it (`switch-client`) replace the session's,
  and one the client does not have is marked removed, so new panes get that
  terminal's `DISPLAY`, `SSH_AUTH_SOCK` and the rest. `-E` (now also on
  `switch-client`) keeps the old values.
- **Breaking: `show-options` without `-g` reads the target session's own
  values**, as tmux's: `show -v status-left` prints nothing unless the session
  sets it (use `-g` for the global value), and `show-options` alone lists only
  what the session sets, where it listed every option.
- **Breaking: a user option set without `-w` or `-p` is the session's**
  (`set @x 1`), as tmux's, where it was global: another session no longer sees
  it. `set -g @x 1` sets a global one.
- **Breaking (library): `tmxr_config::Config`'s session options are now one
  table, `Config::session` (`SessionOptions`)**, in place of the `prefix`,
  `mouse`, `base_index`, `status` and other fields. The config file's keys are
  unchanged.

### Fixed

- **No console windows flash up on Windows**: the server, which runs with no
  console, gave every shell command it started (`run-shell`, `if-shell`,
  `copy-pipe`, `pipe-pane`, and the binds that use them) a console window of its
  own. They now run without one.
- **C-h and C-j reach the program in a pane on Windows**: hjkl, nvim and other
  programs in a tmxr pane got C-h as Ctrl+Backspace and C-j as Ctrl+Enter (the
  pane's ConPTY read their bytes that way), so their own C-h / C-j binds, such
  as moving between editor windows, did nothing. tmxr now sends those two keys
  to a Windows pane as win32-input-mode key events.
- **`synchronize-panes` no longer types into panes that cannot take it**: a
  sibling in copy or clock mode, a dead pane, or one hidden by a zoomed window
  is skipped, as tmux's.
- **`display-message -t` with a target that names nothing** fails with
  `can't find …`, as tmux's; it showed pane `%0`'s values instead.

## [0.6.0] - 2026-10-12

### Added

- **Session names may hold dots** (`new-session -s my.app`, `rename-session`),
  where tmux's turn a dot into `_`. Targets find them: `my.app`, `my.app:1` and
  `my.app:1.0`; a target without `:` that is exactly a session's name is that
  session, any other dotted word still `window.pane`. A `:` is still refused.
- **A bare `tmxr` opens the session named after the current directory**: `tmxr`
  in `~/src/my.app` attaches to session `my.app`, or makes it there (tmux makes
  a numbered session each time). A `:` in the directory's name becomes `_`; `/`
  and drive roots still get a numbered session.
- **`new-session -A`**, as tmux's: attach to the session named by `-s` when it
  exists (even with `-d`), else make it.
- **`[hooks]` in the config**: tmux's global hooks (`set-hook -g`), each a
  command or a list run in order, e.g.
  `session-created = ["new-window -d", "new-window -d"]` for three windows in
  every new session. An unknown hook name is reported; reloading the config
  replaces the global hooks.

### Changed

- **The first bare `tmxr` after a restore** attaches to its directory's restored
  session, or makes that one; it attached to whichever session was restored.

### Fixed

- **C-j and C-h move between panes on Windows in Alacritty, VS Code and other
  terminals that send keys as bytes**: the Windows console reported them as
  Ctrl+Enter and Ctrl+Backspace, so their binds never ran (C-k and C-l did).
  Outside Windows Terminal, those two chords are now read as C-j and C-h.

## [0.5.0] - 2026-10-12

### Added

- **Window and pane options, as tmux's**: a window can hold its own window
  options (`set-option -w`, or a window option set without `-g`) and a pane its
  own pane options (`set-option -p`: `allow-passthrough`,
  `pane-scrollbars-style`, `remain-on-exit` and `synchronize-panes`), over the
  global ones. `-u` gives one back to what it inherits (and with `-g` resets the
  global one to its default), `-U` clears a window's panes' too, and `-o`
  refuses one already set. `show-options -w` / `-p` (and `show-window-options`)
  list a window's or pane's own values; `-A` adds the inherited ones, marked
  `*`. User options (`@name`) can be set on a window or pane too, and formats
  find them pane, window, then global.
- **`automatic-rename`, `synchronize-panes` and `window-size` are options** with
  global values (and config keys), as tmux's: `rename-window` and
  `new-window -n` set a window's own `automatic-rename off`, and `resize-window`
  its own `window-size manual`.
- **`display-popup -k`, `-N`, and `display-popup` on an open popup**, as tmux's:
  `-k` lets any key close a popup whose command has exited, and a second
  `display-popup` changes the open popup (title, styles, border and, with `-N`,
  `-E` or `-k`, how it closes) instead of replacing it.
- **`paste-buffer -r` and `-s separator`**, as tmux's.
- **`menu-style`, `menu-selected-style`, `menu-border-style`,
  `menu-border-lines`, `popup-style`, `popup-border-style` and
  `popup-border-lines`**, as tmux's: a menu's or popup's look when its command
  gives no `-s`, `-H`, `-S` or `-b`. The defaults keep tmxr's look (borders as
  the active pane's, the selected item as copy mode's selection).
- **`display-menu -b` and `display-popup -b` take `simple` and `padded`**, as
  tmux's: ASCII lines, or blank ones that keep the box's size.
- **Menus take the mouse, as tmux 3.6's**: one the mouse opened (or
  `display-menu -M`) highlights the item under the pointer and runs the one the
  button is released on, closing on a release elsewhere; with `-O` a click runs
  an item and the menu stays open. A menu the keyboard opened ignores the left
  button and closes on the others. A right-click let go in place closes the
  menu, as in tmux: hold the button and release over an item.
- **`main-pane-height`, `main-pane-width`, `other-pane-height` and
  `other-pane-width`**, in cells or `N%`, as tmux's.
- **`alternate_on`, `scroll_position` and `selection_present`** format
  variables, as tmux's.
- **A tmux compatibility oracle** (`crates/tmxr-compat-oracle`): the same steps
  run in tmux 3.6 and tmxr, their results compared, over a corpus of layouts,
  formats, list commands, popups, menus and the mouse; CI runs it against tmux
  built from its release.
- **`set-option -F` and `set-window-option -F`** expand the value as a format
  for the target (else the current pane) before setting it, as tmux's.
- **Pane scrollbars, as tmux 3.5's**: `pane-scrollbars` (`off`, `modal` for copy
  mode only, or `on`), `pane-scrollbars-position` (`right` or `left`) and
  `pane-scrollbars-style` (with `width=` and `pad=`). A pane gives its bar the
  columns it takes, hides it on the alternate screen, and its slider shows where
  the view is; clicking above or below the slider pages through the history and
  dragging it scrolls (`copy-mode -S`), bound as tmux binds them. Letting go of
  the slider sends `MouseDragEnd1ScrollbarSlider`.

### Changed

- **Window options without `-g` are the target window's, as tmux's**:
  `set mode-keys emacs` now changes the current window only (it changed every
  window), and `show-options` without `-g` shows that window's own value, empty
  when it has none. Use `-g` for the global value. `show-options` with an
  unknown name fails (`invalid option: …`), as tmux's.
- **`synchronize-panes` is per pane, as tmux's**: typing in a pane reaches the
  window's other panes whose option is on, so `set -p synchronize-panes off`
  leaves one out.
- **Window options are one typed table**, as tmux's: `set-option -a` appends to
  the string ones (styles, formats, sizes), a bad value's error names the option
  (`remain-on-exit: bad value: x`), and a config file whose `mode-keys`,
  `menu-border-lines` or `popup-border-lines` is not one of tmux's names fails
  to load, as other bad values do.
- **Menus and popups are boxed as tmux's**: the title sits on the top border
  from its third cell, in the border's style and without padding; a menu's
  separators join its border (`├───┤`); and a menu with `-b none` keeps its
  border's cells and title. An unknown `-b` fails as tmux's does
  (`menu-border-lines unknown value: …`).
- **Popups close on tmux's keys**: a popup whose command has exited closes on
  Escape or C-c (any key with `-k`), not on any key; and a running popup without
  `-E` closes on Escape or C-c, as tmux's does.
- **`paste-buffer` sends what tmux's sends**: each newline as a carriage return
  (unless `-r` or `-s`), bracketed only with `-p` (it bracketed whenever the
  program asked), and to the target pane alone, not every synchronized pane.
  tmxr's binds all pass `-p`, as tmux's do.
- **The mouse binds are tmux 3.6's**: the wheel over a pane enters copy mode
  without scrolling (the next tick scrolls), and the wheel, drags and double /
  triple clicks pass to a program on the alternate screen or in copy mode, as
  tmux's `#{||:#{alternate_on},#{pane_in_mode},#{mouse_any_flag}}` binds do.
  Found by the oracle.

### Fixed

- **`send-keys` text reaches synchronized panes**: only key names (`Enter`) did,
  so the other panes got a bare Enter; tmux sends both.
- **A pane made shorter keeps its cursor's row**, as tmux's: rows below the
  cursor go first, then rows off the top into the history. The bottom rows were
  cut, so splitting a full pane lost the prompt line and left the cursor on old
  output. Found by the oracle.
- **A border drag ends with a `MouseDragEnd` key**, as tmux's: where the button
  is let go (`MouseDragEnd1Border`, `MouseDragEnd1Pane`, …), so it can be bound;
  the release was dropped.
- **Alt+Escape reaches panes and binds on Linux and macOS**: the client read it
  as a plain Escape (crossterm 0.29's input parser), so `M-Escape` binds never
  matched and programs got one ESC. The release binaries and packages build
  against a patched crossterm until the fix (crossterm-rs/crossterm#1143) is
  released; `cargo install tmxr` builds without it. Found by the oracle.
- **Panes keep their numbers in mirrored layouts**, as tmux's: the main pane
  stays pane 0 though laid out last, and `split-window`, `rotate-window` and
  `swap-pane` then follow tmux's pane list; resurrect restores them so. Found by
  the oracle.
- **`main-horizontal` and `main-vertical` size the main pane as tmux does**: 24
  rows or 80 columns by default (tmxr gave it 60%). Found by the oracle.
- **Sessions list in tmux's order**, by name: `list-sessions`,
  `list-windows -a`, `list-panes -a` and `switch-client -n` / `-p` went by
  creation order. Found by the oracle.

## [0.4.0] - 2026-10-11

### Added

- **Panning, as tmux's**: a window larger than the client (from `resize-window`)
  follows the active pane's cursor, and `refresh-client -L` / `-R` / `-U` /
  `-D [n]` move the view, `-c` goes back to following the cursor; bound to
  `prefix S-arrows` and `prefix DC`. Clicks, border drags and boxes placed at
  the mouse or a pane follow the view. Before, only the window's top-left corner
  showed. `refresh-client` from a command client acts on the current client.
- **`prefix C`** opens `customize-mode`, as tmux's.
- **tmux's menus** on `prefix <`, `prefix >` and the right button over a pane, a
  window's name or the status line's left part, bound as tmux 3.6 binds them. A
  menu item runs against the menu's target and the mouse event that opened it,
  as tmux's: a right-click's items act on the pane clicked.
- **`mouse_word`, `mouse_line`, `mouse_x`, `mouse_y` and `pane_mode`** for
  commands a mouse event runs, and **`copy-mode -q`, `-d` and `-H`**.
- **More of tmux's format language**: `#{<:…}`, `#{>:…}`, `#{<=:…}`, `#{>=:…}`
  (string comparisons, as tmux's), `#{m:glob,text}` and `#{m/r:regex,text}`
  (with `i` for any case), `#{q:…}` and `#{q/e:…}` quoting, and
  `#{=/N/marker:…}` truncation, each checked against tmux 3.6's output.
- **`main-horizontal-mirrored` and `main-vertical-mirrored` layouts** (main pane
  below or to the right), in `next-layout`'s order and on `prefix M-6` / `M-7`,
  as tmux 3.5 added them.
- **vi `#` / `*` in copy mode** search back and on for the word at the cursor,
  as tmux's, through the new `send-keys -F` (arguments are formats) and the
  `copy_cursor_word`, `copy_cursor_x` and `copy_cursor_y` variables. A copy
  command's arguments may start with `--`, as in tmux's binds.
- **Copy-mode actions from tmux**: `other-end` (vi `o`), `scroll-middle` (vi
  `z`), `append-selection-and-cancel` (vi `A`), `toggle-position` (`P`) and
  `cursor-centre-vertical` / `cursor-centre-horizontal` (emacs `C-l` / `M-l`),
  bound as tmux 3.6 binds them.
- **More of tmux's default binds**: the wheel over a window's name on the status
  line switches windows, the middle button pastes the latest buffer, and vi copy
  mode has `BSpace`, `Home`, `End`, `J`, `K`, `C-Up`, `C-Down` and `C-c`, as
  tmux 3.6 binds them.
- **`{ … }` command blocks**, as tmux's: a block is one argument holding the
  commands inside (one per line or `;`), so tmux binds such as
  `if-shell -F 1 { cmd ; cmd }` work in tmxr's commands and binds. Unlike tmux,
  the commands in a block are checked when they run, not when parsed.
- **`-F` and `-f` on the list commands**: `list-sessions`, `list-windows`,
  `list-panes`, `list-clients` and `list-buffers` print each item with a format
  and keep only those a filter is true for, as tmux's do; `list-panes -s` lists
  a session's panes. New variables: `pane_left`, `pane_top`, `pane_right`,
  `pane_bottom`, `pane_at_left` / `_right` / `_top` / `_bottom`, `client_name`,
  `client_width`, `client_height`, `client_session`, `client_termname`, and in
  `list-buffers` `buffer_name`, `buffer_size`, `buffer_sample`.
- **Alert actions**: `bell-action`, `activity-action` and `silence-action`
  (`any`, `none`, `current`, `other`) choose which windows' alerts act, and
  `visual-bell`, `visual-activity` and `visual-silence` (`off`, `on`, `both`)
  whether they ring the client's terminal bell, show "Bell in window 1" (or "in
  current window"), or both, with tmux's defaults; `alert-bell`,
  `alert-activity` and `alert-silence` hooks run when one acts. Alerts used to
  set window flags only, so a bell never reached the terminal.
- **Other users**: `server-access` (`-a` / `-d` user, `-r` / `-w`, `-l`) admits
  other local users to a server, read-only or not, checked on every connection
  by the user its process runs as. The new `socket-access = "users"` config
  option, read when the server starts, opens the socket file (`0666`) or pipe
  (authenticated users) for them; on Unix give the server a `-S` path they can
  reach, as with tmux.
- `attach -r`: a read-only client, whose keys reach no pane and whose commands
  are limited to attaching, detaching, switching and looking.
- **`prefix y`** copies the shell's command line to the clipboard, as
  tmux-yank's does, through the new `copy-command-line` command: tmxr moves the
  shell's cursor to the line's start and end itself (`Home` / `End` for
  PowerShell and cmd, `C-a` / `C-e` elsewhere) and waits for the pane to settle
  rather than for a fixed time. A shell that sends OSC 133 prompt marks needs no
  keys at all: the copy starts where its prompt said the input does.

- `lock-after-time`: lock a client after that many idle seconds (0, the default,
  never does).

- `-e NAME=VALUE`, as often as needed, on `new-window`, `split-window`,
  `respawn-pane` and `respawn-window` (the new pane's environment) and
  `new-session` (the session's); `display-popup -e` may now be repeated too.

- `pipe-pane -I`: the command's output is typed into the pane (`-IO` for both
  directions); closing such a pipe stops its command.

- `display-menu` and `display-popup` follow tmux's style flags: `-s` (the box),
  `-S` (its border), `-H` (a menu's selected item) and `-b` (border lines:
  single, rounded, double, heavy or none). They were accepted and ignored.

- `display-popup -x` / `-y` take tmux's position letters (`R` the right edge,
  `S` above the status line, `P` by the pane, `M` at the mouse, `W` under the
  window's name) and expand formats, and a popup or menu with no `-t` takes its
  formats from the client's current pane.

- Window and pane hooks: `set-hook -w` / `-p` (and `show-hooks -w` / `-p`). An
  event runs its pane's hooks, else its window's, its session's, the global
  ones; a respawned pane keeps its hooks.

- `select-pane -T title` titles a pane (`#{pane_title}`), and resurrect saves
  and restores pane titles.

### Changed

- **Popup and menu placement is tmux's**: `-x` / `-y` are worked out as tmux 3.6
  does, checked against a running tmux. A number for `-y` is now the box's
  bottom edge, not its top; `C` centres as tmux does; `-x R` is the target
  pane's right edge, not the client's; `M` centres the box on the mouse; `-y W`
  works; tmux's `popup_*` variables (`#{popup_pane_right}` and the rest) can be
  used; a letter with nothing to place by (`M` with no mouse event) is 0 instead
  of an error. `display-menu` now follows `-x` / `-y` too; it was always
  centred.
- `wait-for` works anywhere a command list runs, as in tmux: in the middle of a
  list (the rest waits) and from binds, hooks and the prompt. It had to end its
  list and come from a script.

- A `-S` socket's directory is no longer required to be private to its owner, as
  in tmux; a `-L` label's directory still is.

### Fixed

- **Splits size panes as tmux does**: the new pane gets the smaller half (a
  100-column split is 50 + 49, not 49 + 50), and `-l` / `-b -l` sizes and their
  limits follow tmux 3.6's `layout_split_pane`; tmxr also kept a split between
  5% and 95%, which tmux does not.
- **`-t =` off a pane or window** (a click on the status line) means the
  window's active pane, or the session's current window, as tmux's does; it
  failed with "no pane under the mouse".
- **`display-menu` follows tmux's item rules**: an item whose name expands to
  nothing is left out (tmxr showed a separator), and a separator at the top or
  after another is dropped. `#[…]` styles in a menu's title and items are
  applied, and `#[align=centre]` centres the title, instead of being shown as
  text.
- **`swap-window`, `join-pane` and `move-pane` without `-s`** use the current
  window or pane when none is marked, as tmux's do; they failed with "needs -s
  or a marked pane".
- **`new-session -d -x W -y H` makes a W x H window**, as tmux does; a row was
  taken off for the status line.
- **`kill-server` could fail on Linux and macOS** with "server closed the
  connection": the server exited before its reply went out, and a command run
  straight after could reach the server as it closed. The server now removes its
  socket as soon as it starts to exit and sends what it owes its clients before
  it goes.
- **Alert flags follow tmux**: a window is flagged for a bell, activity or
  silence unless a client is looking at it. A bell in the window on screen used
  to flag it anyway, and the current window of a session nobody was attached to
  was never flagged for activity or silence.
- **Passthrough lands where it was printed**: a pane's `tmux;` passthrough (an
  inline sixel, say) is now sent to the terminal from the cell the program's
  cursor was on, inside the pane, as tmux does. It used to go from wherever the
  previous frame left the terminal's cursor, which is stale when the program
  printed text just before the image.
- Resurrect keeps a window's `resize-window` size; it was restored following its
  clients again.

- Resurrect saved a window linked into several sessions once per session, so a
  restore made separate copies of it; it is now saved once and linked again.

- A `display-popup` box stays inside its client when the client is resized:
  moved in, and shrunk when it no longer fits. It used to keep its place and
  size, running off the screen.

- Windows: a pane's program, and the directory splits open in, could be read
  from an unrelated process. Windows keeps a dead parent's pid in its children
  and reuses pids, so an orphan of an older process could pass for the pane
  program's child; only processes started after the pane's program now count.

## [0.3.0] - 2026-10-10

### Added

- tmux's `clear-history` (`clearhist`), which drops a pane's history and keeps
  its screen, and `respawn-window` (`respawnw`), which takes a window back to
  its first pane and restarts it (`-k` when a program still runs). The
  `#{history_size}` format reports a pane's lines of history.
- `pipe-pane` (`pipep`): copy a pane's output to a shell command
  (`pipep 'cat >> ~/pane.log'`), with `-o` to toggle and `#{pane_pipe}` to show
  it. `-I` (the command's output into the pane) is not supported.
- **Prompt history**: Up / Down in a prompt recall earlier entries of its type
  (`command-prompt -T`; the copy-mode search binds use `search`), kept up to
  `prompt-history-limit`; `show-prompt-history` (`showphist`) and
  `clear-prompt-history` (`clearphist`) list and clear them.
- `wait-for` (`wait`): a command client blocks until another signals the channel
  (`-S`), or takes turns at its lock (`-L` / `-U`), for scripts that synchronise
  with tmxr.
- **Hooks**: `set-hook` and `show-hooks`, global (`-g`) or per session, with
  `-a` to append, `-u` to remove and `-R` to run now. `after-<command>` fires
  for every command, in the session it targeted, and `client-attached`,
  `client-detached`, `pane-exited`, `session-closed` and `session-created` for
  those events. Pane and window hooks (`-p`, `-w`) are not supported.
- `display-menu` (`menu`): a menu of commands, picked with the arrows and Enter
  or by an item's key; empty names are separators and `-` names are shown
  disabled. tmxr centres it; tmux's placement and style flags are accepted and
  not followed.
- `lock-client` (`lockc`), `lock-session` (`locks`) and `lock-server` (`lock`):
  the client hands its terminal to the new `lock-command` option (tmux's
  `lock -np` by default) and takes it back when that exits. The client reads no
  keys meanwhile, so a password goes to the lock command, not a pane. A lock
  command that fails or exits non-zero is reported in the status line.
- `resize-window` (`resizew`): give a window a size of its own (`-x` / `-y`,
  `-L` / `-R` / `-U` / `-D` by an amount, `-A` / `-a` for the largest or
  smallest client) that client resizes leave alone, until
  `set-window-option window-size latest`. The rest of the screen is filled with
  `·`. The `#{window_width}` and `#{window_height}` formats are new.
- `link-window` (`linkw`) and `unlink-window` (`unlinkw`): one window shown in
  several sessions, with `-k` to replace the window at the target index and
  `unlink-window -k` to kill a window's last link. A linked window outlives a
  killed session that held it, and `#{window_linked}` says whether it is linked.
- `display-popup` (`popup`): run a command in a box over the panes, which takes
  the client's keys. `-E` closes it when the command exits (`-EE` only on
  success); otherwise it stays until a key. `-w` / `-h` in cells or percent,
  `-x` / `-y`, `-T` title, `-B` no border, `-d` directory (default: the pane's
  current one), `-e` one variable, `-C` to close.
- `customize-mode`: a picker over every option and key bind, each shown as the
  command that sets it; Enter puts that command in the prompt to edit and run.
  `-f` opens it filtered.
- **Activity and silence alerts**: `monitor-activity` flags a window that prints
  while out of sight (`#`), and `monitor-silence N` one quiet for N seconds
  (`~`), globally with `-g` or per window. `M-n` / `M-p` (`next-window -a` /
  `previous-window -a`) now stop at these as well as bells;
  `#{window_activity_flag}` and `#{window_silence_flag}` are new.
- Mouse keys for the status line's parts, as in tmux: `…StatusLeft` and
  `…StatusRight` for `status-left` and `status-right`, `…StatusDefault` for the
  rest outside the window list (`MouseDown3StatusLeft`, `WheelUpStatusDefault`,
  …). `…Status` is now only a click on a window in the list.
- `rgb-colour` option: `on` (the default) sends 24-bit colour as before, `off`
  maps it to the nearest of the 256 colours (tmux's own mapping) for terminals
  without true colour, such as macOS Terminal.app, and `auto` decides per client
  from `COLORTERM`, a `-direct` `TERM` or Windows Terminal.
- `resurrect.processes` takes tmux-resurrect's `~text` (restore a program whose
  command line holds `text`, with its arguments) and `match->command` (restore a
  command line starting with `match` as `command`) forms.
- `run-shell -d delay` (seconds, before it runs; with no command, only the
  wait), `-C` (run a tmux command instead of a shell one) and `-c directory`.
- `SecondClick1Pane` (and the other `SecondClick` keys): the second press of a
  double click.

### Changed

- `run-shell` and `if-shell` wait, as tmux's do unless `-b`: the commands after
  them in their list run once they finish (for `if-shell`, after the command it
  chose, and a `run-shell` in that command is waited for too), and run from a
  script its output goes to the script's standard output (it used to be shown on
  the attached client, with the rest of the list already run). `-b` keeps them
  in the background.
- `DoubleClick` keys are sent once the click time passes after a second press,
  and not at all when a third press follows, as in tmux: a triple click used to
  fire the double click's bind as well.
- The default double- and triple-click binds show the selection for 0.3 s before
  copying it, as tmux's do.
- `find-window` (`prefix f`) matches as tmux's does: the text in window names,
  pane titles and visible pane contents (`-N` / `-T` / `-C` to pick, `-i` to
  ignore case, `-r` for a regular expression), and lists only the windows that
  match. It used to open every window with the text as a fuzzy filter on names.
- `choose-tree`, `choose-buffer`, `choose-client` and `find-window` run from a
  script open on the attached client typed into last, as in tmux, rather than
  failing with `no current client`.
- The client/server protocol is now version 4, for locking: after upgrading,
  restart a running server (`tmxr kill-server`) before attaching.

### Fixed

- Shell commands (`new-window 'cmd'`, `run-shell`, `if-shell`, `copy-pipe`,
  `pipe-pane`, popups) now run with `default-shell` when it is set, as in tmux,
  each with that shell's own flag (`/c` for cmd, `-Command` for PowerShell, `-c`
  for the rest). They used `$SHELL` on Unix and the first PowerShell or cmd
  found on Windows, whatever `default-shell` said.
- `move-window -k` onto the only window of a session ended that session first,
  so the move then failed with `no such session`; the window is now replaced in
  place, as in tmux.

## [0.2.4] - 2026-10-09

### Added

- **Package channels**: releases now publish to the AUR (`tmxr-bin`), the
  kryptic-sh Homebrew tap and Scoop bucket, Alpine (`.apk` on the release) and
  crates.io, as `tmxr-cli` (the name `tmxr` is another project's there); the
  binary is still `tmxr`.
- tmux's `move-pane` (`movep`), `previous-layout` (`prevl`),
  `show-window-options` (`showw`) and `start-server` (`start`), so their names
  and shorthands work as in tmux.
- `set-environment` (`setenv`) and `show-environment` (`showenv`): a global
  environment (`-g`) over the server's own and one per session, with `-u` to
  forget a value and `-r` to keep a variable out of new panes; `-s` prints shell
  commands.

### Fixed

- The server no longer keeps open what the program that started it inherited. A
  script reading the output of something that ran `tmxr new -d` waited until the
  tmxr server exited; on Windows the server got every inheritable handle, and on
  Unix every descriptor not marked close-on-exec.
- Windows: a 32-bit program's current directory was read from the WOW64 layer's
  64-bit process block, which named another directory (`C:\WINDOWS` for a 32-bit
  `cmd`), so splits from it opened there. It is now read from the program's own
  32-bit block.

## [0.2.3] - 2026-10-09

### Added

- **Inline images on Windows**: the Windows release bundles Microsoft's ConPTY
  (`conpty.dll`, `OpenConsole.exe`, MIT), which keeps the end of a program's
  tmux passthrough that Windows' own ConPTY drops; tmxr turns passthrough on
  when they sit beside `tmxr.exe`.
- **Windows: sessions are saved at logoff and shutdown**, as SIGTERM / SIGHUP
  already did on Unix. The server keeps a hidden window for Windows' session-end
  message; before, only the periodic auto-save protected them.

## [0.2.2] - 2026-10-09

### Added

- `select-pane -Z` keeps a zoomed window zoomed on the pane it selects, as in
  tmux (tmxr-navigator.nvim's `preserve_zoom` uses it).

## [0.2.1] - 2026-10-09

### Fixed

- Windows panes keep the environment of the shell that started tmxr. They used
  to get the registry's variables in its place, so a `PATH` extended before
  starting tmxr (a venv, a toolchain, a dev build) was lost in every pane.

## [0.2.0] - 2026-10-09

### Added

- **Mouse keys**: `MouseDown1Pane`, `MouseDrag1Border`, `MouseDragEnd1Pane`,
  `WheelUpPane`, `MouseDown1Status` and the rest of tmux's mouse key names can
  be bound and unbound in any key table, with `-t =` for the pane or window
  under the mouse and the `-M` flags of `send-keys`, `copy-mode` and
  `resize-pane`. The mouse behaviour that was built in is now default binds, so
  `unbind -n WheelUpPane` (for example) turns one part of it off.
- `copy-mode -e`: scrolling back to the bottom leaves copy mode, as the wheel
  does. The flag was accepted before but did nothing.
- `#{mouse_any_flag}`: whether the pane's program asked for the mouse.
- **Emacs copy mode**: `mode-keys emacs` switches copy mode to tmux's emacs
  table (`copy-mode`: `C-Space`, `M-w`, `C-s` / `C-r`, `M-1`… counts, …).
  `mode-keys` now rejects values other than `vi` and `emacs`.
- **Resurrect restores arguments** for programs in the new
  `resurrect.restore-args` list (tmux-resurrect's defaults and `hjkl`), so
  `less app.log` comes back as `less app.log`, not `less`.
- Copy-mode commands `previous-matching-bracket`, `next-paragraph` /
  `previous-paragraph`, `goto-line` and `copy-end-of-line` (with its
  `-and-cancel` and `copy-pipe-` forms), bound as in tmux: `{` `}` `:` `D` in vi
  mode, `C-M-b` `M-{` `M-}` `g` `C-k` in emacs mode.
- `DoubleClick1Pane` / `TripleClick1Pane` mouse keys, bound by default to copy
  the word or line clicked (the copy-mode `select-word` command is new too).
- **Windows: splits and new windows open in cmd's current directory** without
  any shell integration: tmxr reads the directory from the program's process
  (its PEB). What a shell announces (OSC 7 / OSC 9;9) still comes first, which
  PowerShell needs.
- **Incremental search**: emacs copy mode's `C-s` / `C-r` move to the match as
  you type, through `command-prompt -i` and the `search-forward-incremental` /
  `search-backward-incremental` copy commands.
- nvim support for `C-h/j/k/l` lives in the new
  [tmxr-navigator.nvim](https://github.com/kryptic-sh/tmxr-navigator.nvim)
  plugin, tmxr's vim-tmux-navigator.

### Changed

- **Pickers work like hjkl's**: one mode, where typing always filters, arrows
  and `C-n` / `C-p` move and `Escape` closes. The vi-style normal mode (`j` /
  `k`, `g` / `G`, `C-j` / `C-k`) is gone.

### Fixed

- A pane printing faster than the server can parse (`seq` on Linux) no longer
  delays key presses by seconds or grows the server's memory without bound: each
  pane's output waits in a bounded queue that slows the program down, and the
  server repaints during a flood.
- `C-Space` binds now fire on Windows, where the terminal reports the key (byte
  0x00) as `C-2`; `C-@` names the same key, as in tmux.
- A save made right after a program started (`prefix C-s`) now records it; saves
  used to read a list of foreground programs refreshed only on the status tick.

## [0.1.0] - 2026-10-09

### Added

- **First implementation of the tmxr client/server.** A detached server is
  started on demand and owns sessions, windows and panes (openpty / ConPTY,
  `vt100` emulation); clients attach over a Unix socket or an owner-only named
  pipe, or run one command (`tmxr ls`, `tmxr split-window -h`, …) in tmux's
  command language.
- **Built-in defaults port the owner's tmux config**: vim pane selection, splits
  and new windows in the current directory, `M-h`/`M-l`, synchronize panes on
  `prefix x`, vi copy mode with `v`/`C-v`/`y`, tmux-sensible and tmux-yank
  binds, tmux's own default binds (`display-panes` numbers on `prefix q`, alert
  windows on `M-n`/`M-p`, even spread on `prefix E`, …), vim/hjkl-aware
  `C-h/j/k/l` navigation, Tokyo Night status line in the catppuccin layout.
  Overridable from `~/.config/tmxr/config.toml`.
- **The tmux command set of the plan's MVP**, including moving windows and panes
  between sessions (`move-window`, `swap-window`, `join-pane`, `swap-pane -s`),
  `respawn-pane`, `if-shell` and buffers to and from files.
- **Fuzzy pickers** on `hjkl-picker` for sessions (`prefix s`), windows
  (`prefix w`, and `prefix f` to find one) and paste buffers (`prefix =`),
  moving with `j`/`k` or arrows.
- **Mouse** (`mouse on`): click to focus, drag borders, wheel into copy mode,
  drag to copy. With `mouse off` the client leaves the mouse to the terminal.
- **tmux passthrough** (`allow-passthrough`, on by default as in the tmux
  config) forwards programs' `ESC P tmux; …` sequences, such as inline images,
  to the outer terminal. Unix only: ConPTY drops the sequence's terminator.
- **Save and restore of sessions** (`prefix C-s` / `C-r`), auto-save and restore
  when the server starts. Each server (`-L` label or `-S` socket) keeps its own
  saves.
- **Release binaries** for Linux (glibc 2.28 and musl, x86_64 and aarch64, plus
  `.deb` and `.rpm`), macOS (Apple silicon and Intel) and Windows (x86_64),
  published to GitHub Releases with `.sha256` files, and shell completions and a
  man page from the hidden `tmxr --completions <shell>` and `tmxr --man`.

[Unreleased]: https://github.com/kryptic-sh/tmxr/compare/v0.21.3...HEAD
[0.21.3]: https://github.com/kryptic-sh/tmxr/compare/v0.21.2...v0.21.3
[0.21.2]: https://github.com/kryptic-sh/tmxr/compare/v0.21.1...v0.21.2
[0.21.1]: https://github.com/kryptic-sh/tmxr/compare/v0.21.0...v0.21.1
[0.21.0]: https://github.com/kryptic-sh/tmxr/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/kryptic-sh/tmxr/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/kryptic-sh/tmxr/compare/v0.18.1...v0.19.0
[0.18.1]: https://github.com/kryptic-sh/tmxr/compare/v0.18.0...v0.18.1
[0.18.0]: https://github.com/kryptic-sh/tmxr/compare/v0.17.1...v0.18.0
[0.17.1]: https://github.com/kryptic-sh/tmxr/compare/v0.17.0...v0.17.1
[0.17.0]: https://github.com/kryptic-sh/tmxr/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/kryptic-sh/tmxr/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/kryptic-sh/tmxr/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/kryptic-sh/tmxr/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/kryptic-sh/tmxr/compare/v0.12.2...v0.13.0
[0.12.2]: https://github.com/kryptic-sh/tmxr/compare/v0.12.1...v0.12.2
[0.12.1]: https://github.com/kryptic-sh/tmxr/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/kryptic-sh/tmxr/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/kryptic-sh/tmxr/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/kryptic-sh/tmxr/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/kryptic-sh/tmxr/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/kryptic-sh/tmxr/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/kryptic-sh/tmxr/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/kryptic-sh/tmxr/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/kryptic-sh/tmxr/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/kryptic-sh/tmxr/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/kryptic-sh/tmxr/compare/v0.2.4...v0.3.0
[0.2.4]: https://github.com/kryptic-sh/tmxr/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/kryptic-sh/tmxr/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/kryptic-sh/tmxr/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/kryptic-sh/tmxr/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/kryptic-sh/tmxr/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/kryptic-sh/tmxr/releases/tag/v0.1.0
