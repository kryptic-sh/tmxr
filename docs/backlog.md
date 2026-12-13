# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Where the implementation stands (2026-10-10)

Milestones M1–M7 are in code, and every tmux 3.x command is in the command
table. What has been verified, and how:

- **Unit tests** in every crate (Windows locally; CI on Linux and macOS too):
  `tmxr-proto` (codec, golden wire bytes, endpoints, owner-only pipe DACL),
  `tmxr-command` (tokenizer, getopt flags, command table, key names, formats),
  `tmxr-config` (defaults = tmux.conf port, layering, parity with the tmux
  binds), `tmxr-term` (PTY spawn incl. ConPTY, vt100 hooks, key/paste/mouse
  encoding, foreground-process inspection), `tmxr-server` (layout, ANSI backend
  and colour mapping, overlays, menus, copy mode, resurrect), and `tmxr-client`.
- **End to end** by `apps/tmxr/tests/e2e/` (harness in `main.rs`, tests by area
  in its modules): the real binary in a ConPTY locally and in a pty on every CI
  platform, each test shown to fail when the code it covers is broken. It drives
  attaching, typing, splits, navigation, the pickers, copy mode (vi and emacs),
  buffers, mouse clicks, drags and the wheel, every command family including
  hooks, menus, popups, locking, `run-shell` / `if-shell` ordering and linked
  windows, resurrect, and the status line's cells and colours. The test names
  say what each covers.
- **Seen in a real terminal** (2026-10-10, Windows Terminal 1.24, by
  screenshot): two panes, the vertical border and the catppuccin status line
  draw as the tests expect. hjkl's own handoff to tmxr was checked too (see
  Cross-repo work). Alacritty 0.17 (2026-10-21, on Arch, in a Hyprland nested in
  `kwin_wayland --virtual`, screenshot with `grim`): two panes, the border with
  tmux's half-coloured active indicator, bold red, underline, accented letters,
  CJK wide characters and the status line draw right. Not looked at in any other
  terminal, nor with vim in front of the navigator.
- **Not run on macOS locally**: the `cfg(unix)` arms (socket dir checks, peer
  uid, `setsid` spawn, `/proc` and `proc_pidinfo` inspection, the client's
  `/bin/sh` lock command) are tested by CI on every push to `main`. Linux ones
  can be run here too: WSL Ubuntu has cargo and tmux 3.6 (a clone in WSL's own
  filesystem builds fast); `detach_client_p_hangs_up_the_clients_parent` was
  shown to fail there with `hang_up_parent` doing nothing (2026-10-16).
- **The server's pipe refuses other Windows users**: CI's `pipe-acl` job makes a
  second local account, whose `tmxr ls` on the owner's pipe fails with
  `Access is denied. (os error 5)` while the owner's succeeds. Shown to go red
  (2026-10-09) with Everyone added to the DACL.

## Bugs found by review (2026-10-29)

A read-only review of the whole tree by sub-agents, after v0.12.2. What it found
and was fixed is in the changelog; what is left is below. _Reproduced_ means run
on 2026-10-29 against a debug build and, where it says so, tmux 3.6 with
`-f /dev/null`. _Read_ means confirmed by reading the code, not run. _Reported_
means as the reviewer said, not checked.

### Wrong against tmux 3.6

- **`#{pane_current_command}` on Linux reads `/proc/<pid>/comm`** (_read_),
  which Linux cuts to 15 characters; tmux's `osdep_get_name` reads argv[0] from
  `/proc/<pid>/cmdline` and the format runs it through `parse_window_name`
  (strip a leading `-` or `exec `, cut at a space, take the basename). Not
  changed because it also renames every automatically named window on Linux (a
  `#!` script shows its interpreter, a login shell `-bash`), which wants its own
  oracle cases first.
- **`suspend-client` then `fg`** (_read_): the `ServerMsg::Suspend` arm in
  `tmxr-client` does not pause the input thread as the `Lock` arm does. The
  reviewer measured `Guard::enter`'s kitty query waiting out 2 s beside a
  blocked reader; the stall was not reproduced here.
- **A destination of `-N` with no session** (`target.rs` `destination`) was not
  compared with tmux; window ids (`@1`, `sess:@1`) and `+N` / `-N` after a
  session match tmux 3.6.
- **Command output from a bind is not shown in view mode** (_read_ 2026-11-08):
  tmux's `cmdq_print` shows any command's output run for an attached client
  (`bind x list-keys`, a foreground `run-shell` with no `-t`) in its active
  pane's view mode; tmxr's `Server::report` shows one line in the status line
  and more in a text overlay. `run-shell -t` / `-b` use view mode
  (`copy::add_to_view`) since 2026-11-08.
- **View mode's edges** (_read_ 2026-11-08, `copy::add_to_view`): it replaces a
  copy mode the pane was in, where tmux stacks the view over it and returns to
  the copy mode on leaving; its screen (`Pane::view`) is not resized with the
  pane, so output added after a resize wraps at the old width;
  `refresh-from-pane` in a view reads the pane, not the view.
- **A `split-window` whose program cannot start fails** (_reproduced_
  2026-11-04; kept 2026-11-08): `split-window -t o no-such-program arg` makes
  tmux fork a pane whose exec fails, so the command succeeds and the pane dies
  at once (kept dead under `remain-on-exit`); tmxr's `Pty::spawn` finds no
  program and the command fails with `could not start pane: …`. The id is used
  up either way (`a_failed_split_spends_its_pane_id`). Matching tmux means
  making a pane with no program, dead from the start.

### Reported, not checked

- **Hanging up a dropped connection on Windows** (2026-11-10): `conn::hang_up`
  flushes the named pipe (interprocess's `DuplexPipeStream::flush`) and then
  calls `DisconnectNamedPipe`. `a_connection_the_server_drops_is_closed` passes
  on Windows and times out with the Windows `hang_up` made a no-op (checked
  2026-11-13). The flush blocks until the client has read everything sent, not
  only while the pipe's buffer is full, so a detached client whose console is
  paused keeps one more writer thread blocked while it is paused (its reader
  thread was already left behind before this change). No e2e test covers the
  hang-up: the tmxr client exits on its reply or `Detached` without waiting for
  the end of the stream, so the unit test drives a raw connection.
- **A connection whose writer thread cannot start stays open** (`conn.rs`,
  `accept_loop`, 2026-11-10): when spawning the writer fails, the reader thread
  is already running and holds the stream, and nothing hangs it up; the server
  is sent `Disconnected` and forgets the client, which waits until it hangs up
  itself.
- **A job whose thread cannot start** (`jobs.rs`, 2026-11-10): the reply path is
  tested (`a_job_that_cannot_start_fails_its_waiting_client` calls
  `job_failed`), but nothing tests that `start_job` reaches it, because no test
  can make a thread spawn fail. For `run-shell -b` / `if-shell -b`, which have
  no waiting client and no `ctx.client`, the error only reaches the server's log
  (`tracing::warn!`), not `show-messages`.
- A long `command-prompt` input runs off the screen's edge (`draw_ask`) where
  tmux scrolls it.
- `backend::Links::carrier` searches a table that only grows.
- `#[none]` resets colours too; `fg=1` sets nothing and `fg=Red` becomes RGB
  rather than palette red (not compared: no command shows a style as drawn).
- `--import-tmux-conf` joins a line ending `\\` to the next and imports both
  sides of `%if` / `%else`.
- X11 `cmyk:` colour parsing is quadratic in its input (160K characters took 5.9
  s for the reviewer; whether vt1k caps an OSC's length was not checked).

### Behaviour that is tmux's, though it surprises

- **`formats.toml`'s date cases differ against a tmux built on this machine**
  (seen 2026-11-02 with a scratch tmux 3.6 and Arch's 3.8, `LANG=en_US.UTF-8`):
  tmux formats `%c` and `%x` by the locale (`Wed 15 Nov 2023 06:13:20 AM PST`,
  `11/02/2026`), tmxr as C (`Wed Nov 15 06:13:20 2023`, `11/02/26`). CI's oracle
  passes; its locale was not checked. Whether tmxr should follow the locale was
  not decided.
- **`keys_match_tmux` failed once against a scratch tmux 3.6 and passed on
  rerun** (2026-11-02, case not captured): tmux 3.6's client sometimes splits
  keys that arrive in one write, which is why the extended-keys cases send one
  key at a time. Watch CI for the same.
- **`swap-window` selects the opposite way to tmux's manual**: tmux 3.6 moves to
  the swapped index with `-d` and stays put without it. tmxr follows what tmux
  does, not what its manual says.
- **A layout nested past 1000 splits is refused** (`layout.rs` `MOST_NESTED`),
  where tmux 3.6 reads it. No window a terminal can show nests near that deep;
  the bound keeps the recursive parse and layout off the stack's end.

Not reproduced and dropped: a DCS cancelled by CAN swallowing the text after it
(tmux 3.6 shows nothing either).

Not reviewed: `binds.rs`'s `list-keys` formatting, `prompt.rs`'s placement
arithmetic, the Windows half of `access.rs`, `copy/tests.rs`, the layout
presets, most of `vars.rs`, and the Windows parts of `process.rs` (skimmed).

## The session picker's preview (2026-11-04)

- **Restyle the picker after hjkl's file picker** (asked by the owner
  2026-11-10: "the session picker looks kinda ugly"). Today `render.rs`
  `draw_picker` draws one bordered box titled `{title} {matched}/{total}`, a
  `> ` query row, the list and, for windows, a preview under a `─` rule, all
  inside that one box. hjkl's (`apps/hjkl/src/render.rs`, `picker_overlay` and
  `render_picker_input_and_list`) is a centred popup with:
  - the query in its own bordered box, titled
    `picker — {kind} — {matched}/{total}` in the active border colour, with a
    `/ ` prompt;
  - the list in a second bordered box in the plain border colour, the selection
    a bold row on `picker_selection_bg`, matched characters bold in the
    search-match colour;
  - when the popup is wide enough, the preview beside the list (an even split)
    through `hjkl_picker_tui::preview_pane`.

  To decide before building:
  - Does the session picker get a side preview? It previews today by drawing the
    session in the whole client (`render::shown`).
  - Which tmux options supply the colours, in place of hjkl's theme fields
    (`pane-active-border-style`, `mode-style`, …)?
  - Should the drawing be shared through `hjkl-picker-tui` instead of copied?
    That is an hjkl change, coordinated with the hjkl session like the
    `handle_key` bump.

  Not compared side by side in a terminal yet.

- **A previewed session with no client keeps its last client's size** (asked by
  the owner 2026-11-10: the preview "should render at the current viewport size
  when it's the last client connected"). A window takes its size from the
  clients attached to sessions that hold it (`window_client_size` in
  `server/attach.rs`); with none it keeps the size it had (`None` there), as
  tmux's does. So when the smaller client of a session leaves, the session stays
  that small, and `render::shown` draws it inside the larger previewing client
  cropped or padded. Wanted: while the picker previews a session no client is
  attached to, the previewing client counts as its client, so its windows take
  that client's size.
  - Checked against the live server (2026-11-10): one client attached, and
    sessions with no client still at 112×27 and 112×57. So the client did go
    when its terminal closed, and a lingering client is not the cause. Whether
    an abandoned client could linger was not tested by closing a terminal on
    purpose.
  - To decide: resize the real windows while previewing (programs get SIGWINCH
    and redraw at the client's size; switching to the session then needs no
    resize), or only draw at the client's size without resizing (programs do not
    redraw, so the preview stays cropped or padded). The owner's wording reads
    as the first.

- **What it leaves out** (`render::shown`, `Session::seen`): the `+` marks are
  worked out when the picker opens, so output arriving while it is open adds
  none until it opens again. The preview is drawn, not switched to: mouse clicks
  on the status line while it is open act on the client's own session, and the
  previewed session's windows keep their own size (a larger one is panned as any
  is). A peek counts as seeing a session once the highlight moves off it or the
  picker closes; a session shown by another client never has a `+`. Checked by
  `session_picker_shows_the_highlighted_session_in_the_client` on Linux only;
  not tried by hand.

## tmux 3.8 features tmxr does not have yet

The owner asked (2026-11-27) for tmxr to follow tmux 3.8; these are the parts of
3.8 that are subsystems rather than behaviour changes, left for their own work.
Each was read in tmux 3.8's source (`options-table.c`, `colour.c`, `hooks.c`),
not tried.

- **Themes.** 3.8 has ten theme colours (`themeblack` … `thememagenta`,
  `colour.c`) set by the `theme` option (detect, ANSI, light, dark) and the
  `light-theme-*` / `dark-theme-*` options, and many defaults use them
  (`message-style` is `bg=themedarkgrey,fg=themewhite`, `clock-mode-colour`
  `themeblue`, the mode formats `#[fg=themelightgrey]`). tmxr has none of it:
  its style parser does not know the names, and its pickers draw a row's text
  without reading `#[…]`, so 3.8's `#{tree_mode_format}` and the other mode
  formats stay 3.6's (`mode_formats_as_tmux` is in `known_divergences.toml` for
  it). The colour options 3.8 made strings (`clock-mode-colour`,
  `cursor-colour`, `display-panes-colour`, `display-panes-active-colour`) are
  strings in tmxr too.

- **Scrollbars as tmux 3.8 draws them** (not done; read in 3.8's `window.c` and
  `window-copy.c`). 3.8 has `off`, `on`, `modal` and a new `auto-hide`: only
  `on` reserves columns (`window_pane_scrollbar_reserve`); `modal` (in a mode)
  and `auto-hide` (always) are overlays drawn over the pane, shown while
  scrolling (`window_pane_scrollbar_show` in the copy-mode scrolls) or while the
  mouse hovers over the bar (`server_client` on motion), hidden
  `pane-scrollbars-timeout` (500 ms) after, a new window option. tmxr's `modal`
  still narrows the pane in copy mode (`scrollbar::content`), and it has neither
  `auto-hide` nor the timeout; `scrollbars_modal_in_copy_mode` is in
  `known_divergences.toml`. Following it means a per-pane shown-until time, the
  server tick redrawing when it passes, the overlay drawn and hit by
  `scrollbar::draw` / `hit` inside the pane's cell, and hover from motion
  reports (only sent with `mouse on`).
- **A slider drag ends one row off tmux 3.8's**
  (`a_slider_drag_ends_on_the_slider`, in `known_divergences.toml`: tmxr's view
  ends at 152, 3.8's at 159). Not traced; likely the scrollbar rework above
  (3.8's `window_copy_scroll1` says the status line's offset is already in
  `sl_mpos`). The 3.7, 3.7b and 3.7c packages in the pacman cache can bisect it.
- **A click on an open menu's item closes it in tmux 3.8** where tmxr's menu
  (from 3.6) keeps it open (seen by a reviewer 2026-11-02, with the mouse on or
  off; not checked against 3.8's `menu.c`).
- **tmux 3.8's new hooks are taken but not fired.** `set-hook` takes them and
  `show-hooks` lists them in 3.8's order (`hooks::NOT_FIRED`), so a config
  setting one loads, but nothing runs: `client-created`, `client-closed`,
  `marked-pane-changed`, `session-added-to-group`, `session-removed-from-group`,
  `pane-activity`, `pane-bell`, `pane-command-started`, `pane-command-finished`,
  `pane-shell-prompt` (the last three from OSC 133 marks), `pane-created`,
  `pane-moved`, `pane-resized`, `pane-mode-entered`, `pane-mode-exited`,
  `pane-prompt-opened`, `pane-prompt-closed`, `window-created`, `window-closed`,
  `window-zoomed`, `window-unzoomed`. 3.8 also gives hooks keys and values
  (`hooks_insert_event`; `wait-for -v` shows them) and monitor hooks
  (`set-hook -B`), which tmxr has none of. Each fires where tmux 3.8's
  `hooks_insert_event` calls are; firing one means moving its name from
  `NOT_FIRED` to `EVENTS` with an e2e test that it runs.

## Gaps found by review (2026-11-02)

A read-only review after v0.14.0, looking for input or terminal state that tmxr
hands a pane's program differently from tmux, as the drag bug did. Each was
_reproduced_ by the reviewer against tmux 3.8 (`/usr/sbin/tmux`, the oracle's
`corpus/tmux.conf`), with a fake outer terminal driving the client and
`stty raw -echo; exec cat -v` in the pane to show the bytes it gets. The symbols
named were checked by reading; the runs were not repeated.

- **A synchronized-output hold outlasts a full redraw** (_reproduced_ by the
  slice-4 reviewer against tmux 3.8, 2026-11-02): tmux ends a hold on any
  `REDRAW_PANE` (`screen-redraw.c` calls `screen_write_stop_sync`): OSC 4 / 10 /
  11 / 104 / 110 / 111, entering or leaving copy or a choose mode,
  `respawn-pane`, `resize-pane`, `send-keys -R`, a whole-window client redraw
  (attach, select-window), an active-pane change between differing window
  styles. tmxr's hold (`tmxr_term::sync`) lasts through these to the `l` or
  `SYNC_TIMEOUT`, and DECRQM `?2026` says 1 meanwhile. Arguably better for the
  user; a deliberate difference until a program is seen to mind. Related: a
  palette change mid-hold recolours the held frame (`draw_screen` and
  `pane_style` read the live palette); `window_offset` follows the held cursor
  where tmux's `tty_window_offset1` follows the live one (only when the client
  is smaller than the window); a screen switch there and back within one read
  does not end the hold; after copy mode tmxr goes back to the held frame where
  tmux shows the live screen.
- **Synchronized output not covered by a test**: no test fails if
  `set_holds_sync(false)` leaves `popup.rs`, or if `render.rs`'s `cursor_style`
  / `cursor_colour` / `window_offset` go back to the live screen. (Windows'
  built-in ConPTY forwards `?2026h`, build 26300, 2026-11-04:
  `a_synchronized_redraw_reaches_the_terminal_whole` runs there too.)
- **With `mouse off` the terminal reports every motion** (_read_, slice-2
  review): `mouse::capture` is one bool, so the client's capture turns on
  1000/1002/1003/1006 whatever the program asked; tmux copies the program's own
  mode (`tty_update_mode`). Programs get the same bytes (`encode_mouse` filters
  by their mode), but each motion goes through `mouse::handle`, which sets
  `key_at`, so a key typed within `assume-paste-time` of a mouse move counts
  toward a paste. Fixing it means the protocol's `ServerMsg::Mouse` carrying the
  mode.
- **A drag into another pane with `mouse off`** (_read_): tmux places a drag at
  the previous event's cell (`lx` / `ly`) and drops it outside that pane, so the
  first motion into a new pane is lost; tmxr sends it.
- **A popup's program gets no mouse**: tmxr's popups take none, with the mouse
  on or off; tmux gives a popup's program its mouse.
- **Not covered by a test**: with `mouse off`, the copy-mode check in
  `pass_through` for a pane other than the active one, read-only clients, a menu
  or another overlay, the `fire_double_clicks` guard, and a capture change on a
  second client or after a session switch. The full-queue resends were shown
  only by manual SIGSTOP runs (client stopped while the pane printed 4000
  screens, then asked for the mouse, or set its cursor's shape: `?1003h` and
  `CSI 5 q` reached the terminal with the fixes, never without), not by a test.
- **Mouse buttons 8 and up (back and forward) never reach a program.** tmux
  passes SGR 128+ through (`input_key_get_mouse` uses `m->sgr_b`); crossterm
  (the kryptic-sh fork in `Cargo.lock`) fails to parse any button past 7
  (`parse_cb`: "We do not support other buttons"), so the client never sees
  them. Blocked on crossterm.
- **The UTF-8 (1005) mouse form has no position limit** (_read_): `encode_mouse`
  drops only values that are not chars, where tmux's `input_key_get_mouse` drops
  a position past `0x7ff - 0x21`. Matters only past about 2000 columns.
- **Programs cannot learn the pixel size.** `pty.rs` opens and resizes ptys with
  `pixel_width` / `pixel_height` 0, and `Hooks::unhandled_csi` does not answer
  `CSI 14 t` / `16 t` / `18 t`; tmux sets the pane's pixel size and answers them
  (`input_csi_dispatch_winops`). Image previewers (yazi, chafa, timg) mis-size
  or refuse images. Needs the client to send its terminal's pixel size, which
  touches the protocol.
- **Extended keys: what the 2026-11-02 change left** (slice-5 review):
  - Windows is not verified: a ConPTY pane under `extended-keys always` gets
    extended keys only when its program asks (`InputModes::key_level`, so
    conhost keeps reading C-BSpace as 0x08, per commit 9faac49); whether ConPTY
    passes `CSI 27;…~` to a program that asked (WSL, nvim) was not checked. A
    ConPTY shell that did not ask now gets C-Enter, S-Enter and C-Tab as legacy
    bytes, where it got CSI u before.
  - Popups and `send-keys` (`copyline.rs` `key_to_one_pane`) never call
    `conpty_key`, so C-h / C-j there reach a Windows program as raw 0x08 / 0x0a,
    not win32 input events (older than this change).
  - A popup keeps the `extended-keys` / `extended-keys-format` it opened with;
    tmux's `input_key_extended` reads the option on every key.
- **Query replies that still differ from tmux 3.8** (_reproduced_ by the slice-3
  reviewer, 2026-11-02, `Hooks::private_mode` / `cursor_blinks` in
  `emulator.rs`):
  - `?2031` after `CSI ?2031h` answers 2 where tmux says 1: tmxr sends `?997`
    only in answer to a `?996`, never unasked, so "reset" is the honest answer.
  - `?12` after `CSI ?12l` on the default shape, with a blinking `cursor-style`:
    tmux 2, tmxr 1. tmux records `MODE_CURSOR_BLINKING_SET`; vt1k cannot tell
    `?12l` from mode 12 never set.
  - `CSI ?1:2$p` (a colon parameter) gets an answer; tmux's `input_get` refuses
    it. `CSI ?70000$p` echoes 65535 (vt1k keeps parameters as `u16`).
  - Nothing tests the popup's `cursor-style` wiring (`Server::popup_output`);
    the pane path is tested.

Checked by the reviewer and matching tmux: the one-byte, 1005 and 1006 mouse
encodings (1015 ignored by both), mouse into a pane off the window's origin and
under a status line at the top, the wheel in an alternate-screen program without
the mouse (neither sends arrows), bracketed paste, legacy keys (F1–F12 with
modifiers, DECCKM cursor keys, Home/End/Ins/Del/PgUp/PgDn, BackTab, C-Space,
M-Enter, M-BSpace), DA2, DSR 5/6, DCS `tmux;` passthrough and DECSCUSR. Differs
harmlessly: a drag past a pane's edge is clamped to it where tmux drops it, and
the one-byte form keeps Shift on a release. Lower impact, not filed separately:
`CSI E` (keypad 5) and F13 and up are dropped where tmux passes them. Not
compared: OSC 52, titles, zoomed or panned windows, copy-mode clicks on a
mouse-enabled pane.

## Plan 18, closed (2026-11-10)

The kitty keyboard plan (`docs/plan/18-kitty-keyboard.md`, deleted as it
shipped) left these; its decisions are in the code's docs, the changelog and the
plan 18 sections here.

- **Considered and declined: `kitty-keys always`** (the owner, 2026-11-09).
  `kitty-keys` takes `on` and `off` only, unlike tmux's `extended-keys always`:
  the kitty protocol is one a program asks for, and kitty encoding sent to a
  program that did not ask breaks it.
- **Not tried by hand in real terminals**: Alacritty, kitty, foot, Ghostty and
  WezTerm (kitty tier), xterm (xterm tier and legacy), tmxr inside tmxr and tmxr
  inside tmux (legacy, as tmux answers no kitty query). Every tier is tested
  against the e2e harness's terminal and the xterm tier against tmux 3.6 through
  the oracle. Windows is listed under "To check by hand on Windows".

## Plan 18's client (2026-11-10)

- **A late answer from one probe can end the next one early** (`Keys::probe` in
  `tmxr-client`'s `terminal/probe.rs`, through ttyr's `collect_answers`): after
  a probe times out, a server-initiated `lock-client`, `suspend-client` or
  lock-after-time can start a new probe before the late answers arrive, and the
  stale DA1 ends it with partial answers. Keys the user types come after the
  late answers, so their own prefix+C-z cannot trigger it. Found by reading.
- **tmxr inside tmxr whose outer server has `kitty-keys off` reports the kitty
  tier.** The outer pane's emulator still answers the kitty query (`CSI ? u`,
  the `(Some(b'?'), 'u')` arm of `tmxr-term`'s `emulator.rs`) with `CSI ? 0 u`
  while it ignores every push, pop and set, so the inner client's probe sees a
  flags report before DA1, reports it (`KeyboardReport::kitty`), and pushes
  flags the outer server drops. Keys still work (the outer pane encodes legacy),
  but the tier is wrong, which step 7's `list-keys` marks will read. Options:
  (a) a pane under `kitty-keys off` does not answer the query at all, as a
  terminal without the protocol does, so programs time out to DA1 as they do on
  xterm; costs nothing for programs that send DA1 behind it (as the protocol's
  spec advises) and a wait for those that do not. (b) It answers in a form the
  inner client reads as legacy, which no form of `CSI ? flags u` is: the
  protocol has no "unsupported" answer, so this needs tmxr's own signal (say,
  the inner client trusting `kitty-keys` from `TMXR`), and helps only tmxr's own
  client. Found by reading; not tested.
- **`docs/plan/03-protocol.md`'s `TerminalInfo` is stale**: it lists
  `{ cols, rows, term, job_control }`, without `tty` or `colour_answers`, and
  its `ClientMsg` list lacks `Keyboard`, and its `ServerMsg` list
  `KeyboardFlags` and `ExtendedKeys`.
- **Unix client tests run on Linux only so far; their macOS run is CI's first.**
  The panic-restore tests in `tmxr-client`'s `terminal/guard/tests.rs`:
  `a_panic_gives_the_terminal_back_once`, whose pty fixture is made the
  controlling terminal with `setsid` and `TIOCSCTTY`, and
  `a_panic_gives_a_terminal_that_is_not_the_controlling_one_back_once`, with
  `setsid` alone; both read the pty's termios through its master side
  (`tcgetattr`) once the fixture exits. The probe's reader tests in
  `terminal/probe.rs` (`reader_tests`), which drive `ttyr`'s `Reader::from_fd`
  over a `UnixStream::pair()`. And the e2e
  `a_client_without_a_controlling_terminal_attaches` (`sessions.rs`), which also
  reads termios through the master side.
- **A client with no controlling terminal never sees a resize.** `SIGWINCH` goes
  to the foreground process group of the terminal's session, and a pty that is
  no session's controlling terminal (a client under a `setsid` launcher) has
  none, so ttyr's reader never reports `Event::Resize`. Such a client keeps the
  hello's size and the one `Keys::resized_since` check after `Keys::open`. A
  limit, not a regression: HEAD before raw mode moved to stdin (`Keys::open`'s
  `tty`) could not attach such a client at all, and 0.15.0 relied on `SIGWINCH`
  too. A possible fix is polling the size (`Reader::size`) on a timer while
  attached. Found by reading; not tried.
- **The Windows client's input mode is chosen by `WT_SESSION`**
  (`terminal::reads_vt` in `tmxr-client`, plan 18 step 8): VT input with
  win32-input-mode under Windows Terminal, the console's key records elsewhere.
  Decided because records carry more than the VT input conhost makes of them
  (releases, AltGr, Ctrl+4, the keypad). What it costs:
  - `WT_SESSION` is inherited: a client run from a shell under Windows Terminal
    over SSH, or in a console another program made inside it, takes itself to be
    in Windows Terminal. One inside a tmxr pane (`TMXR` set and not empty) does
    not. Other terminals that speak win32-input-mode (WezTerm) are read as
    records, probed only as below.
  - Outside Windows Terminal the probe asks only for synchronized updates and
    the terminal's colours (decided by the owner 2026-11-13; `Keys::probe`):
    keys come as records whatever the terminal speaks, so no kitty or xterm
    tier. The answers come back as records no key made (no virtual-key or scan
    code), which ttyr reads as the terminal's bytes. The ttyr session found it
    on 2026-11-13 inside a tmxr 0.15 pane (built-in ConPTY, Windows 11 build
    26300): a pane's `CSI c` went out through ConPTY and the outer terminal's
    answer came back as such records, one per character. Checked here by
    `a_console_handing_over_records_is_asked_for_sync_and_colours` (records
    injected into a real console) and by the e2e attach under the harness's
    ConPTY, which answers at once. Not tried by hand behind Alacritty or VS
    Code, nor in Windows 10's conhost: a console that does not answer DA1 makes
    each attach wait the client's `PROBE_WAIT`. Still not asked there: the
    colour scheme (mode 2031 reports, `#{client_theme}`), later colour answers
    (`TerminalInfo::colour_answers` stays false, so the server's repeated OSC
    10/11 queries and a pane's OSC 4 palette queries are not sent on), each a
    possible next step now that answers are known to come back.
  - Considered and declined: VT input everywhere. It would probe everywhere, but
    conhost's VT input carries no releases or AltGr state, and a terminal's C-j
    still arrives as conhost's Ctrl+Enter encoding.
- **Releases are told by the key, not by the client** (`Server::release_comes`
  in `server/releases.rs`): a key `KeyEncoding::Windows` (a console key record)
  is held for its release from any client, besides every key from a client asked
  for kitty flag 2. Considered and declined: a `releases` field in
  `KeyboardReport` (protocol 15). The client cannot know its keys have releases:
  under Windows Terminal it asks for win32-input-mode, and if ConPTY ignored the
  request its keys would come as plain VT with none, leaving every key held. The
  encoding on each key says which it got. What it rests on: every console key
  record's press is followed by a release. An Alt code's character is the one
  that has none of its own (the console types it on Alt's release), and not only
  when the user types an Alt code: conhost and ConPTY make Alt+numpad sequences
  themselves for characters the layout lacks (`€` on a US layout, box drawing,
  text pasted into conhost). Since ttyr 861f668 its `ConsoleKeys` follows that
  press with a release at once, in record mode and in win32-input-mode; before,
  such a key stayed held for a flag-2 program until typed again, focus moved or
  the client went. Not checked against a real conhost. Costs:
  - A Windows client given kitty flags (its terminal answered the query) has its
    held console keys released when its flags lose flag 2 (`release_held`),
    before their own releases come, which then go nowhere. Harmless.
- **A console key record's lone Escape is held for `escape-time`**, though Alt
  comes as a modifier on its records, so a user typing Escape then x quickly
  gets M-x, as from any tmux terminal (`escape_time_makes_escape_and_a_key_meta`
  checks it on Windows too). Its release, which the console reports before the
  next key is pressed, waits with it (`Attached::pending_escape_release`):
  dropped where the Escape makes the next key Meta, sent after the Escape where
  it goes alone. Step 8 first sent the waiting Escape as its release came, which
  broke Escape-then-key as Meta on every Windows client (CI run 42746257324).
  Not holding a console record's Escape at all (and kitty's `CSI 27u`, under the
  kitty encoder) would type Escape then x as Escape and x; not done, as tmux
  holds every lone Escape.
- **The Windows e2e tests run the Windows Terminal path only through
  `ctrl_hjkl_move_between_panes_in_windows_terminal`**, which sets `WT_SESSION`:
  the client asks the harness's ConPTY (the system's conhost, made in
  win32-input-mode by portable-pty) for VT input and win32-input-mode and probes
  through it. Whether conhost answers that probe with VT bytes or with key
  records encoded as win32-input-mode (which ttyr 861f668 reads back as bytes
  when they carry no virtual-key or scan code) is not known; either way the test
  passes, locally (Windows 11 build 26300) and on CI's built-in and
  bundled-ConPTY jobs (run 42966281779). It asserts the quickest attach, with
  `WT_SESSION` and without (where the client reads records and probes for sync
  and colours), takes less than the client's `PROBE_WAIT`, and that no answer
  (`[?`, `]10;`, `]11;`) was typed into the pane. It sends C-j and Ctrl+Enter as
  win32-input-mode records, which pass only if conhost re-encodes them so.
  Kitty, xterm-tier and probe e2e tests stay Unix only: ConPTY is not known to
  hand the client's queries on to the harness's terminal.

## Plan 18's xterm tier (2026-11-10)

- **Ctrl+Shift with a letter from an xterm terminal reaches a pane unshifted.**
  xterm reports Ctrl+Shift+a as `CSI 27;6;65~`; tmux passes the `A` (65) on to a
  modifyOtherKeys level 2 pane, tmxr the unshifted `a` (97), as it does for a
  kitty terminal's (`encode_key` takes ttyr's unshifted key); the event says it
  came as xterm's (`KeyEncoding::Xterm`), so the encoder could send the shifted
  key for those. Binds keep C-S-h apart since step 7. The oracle reports it
  (`corpus/known_divergences.toml`,
  `ctrl_shift_letter_from_an_xterm_terminal_reaches_a_pane_unshifted`).
- **Key names, plan 18 step 7** (2026-11-10, `tmxr-command`'s `keys.rs` and
  `keys/names.rs`, `keyboard::needs` in tmxr-server):
  - _Declined:_ kitty's lock modifiers (`caps_lock+`, `num_lock+`) as part of a
    key, though the plan named them. A bind keyed on Caps Lock would make every
    key typed with it on miss its bind unless matching ignored the lock, and
    then the name would mean nothing; they are refused as unknown keys.
  - Where tmxr names a key differently from tmux 3.6, deliberately: `C-S-H`
    lists as `C-S-h` (tmux reads xterm's Ctrl+Shift+h as C-S-H and kitty-form
    keys as C-S-h; tmxr makes them one key); tmux's own `M-S-h` lists as `M-h`,
    `S-h` as `h` and `M-S-H` as `M-H`, the Shift dropped (tmux lists each as
    written). `corpus/known_divergences.toml`,
    `list_keys_prints_a_shifted_name_as_the_key_tmxr_reads`.
  - That dropped Shift differs at modifyOtherKeys level 2: tmux sends
    `send-keys M-S-h` as `CSI 27;4;104~` and `S-a` as `CSI 27;2;97~` (also under
    `extended-keys always`, and `S-1` as `CSI 27;2;49~`); tmxr sends
    `CSI 27;3;104~` and `a`. Pre-existing (HEAD dropped it too).
    `known_divergences.toml`,
    `send_keys_keeps_shift_beside_a_character_at_level_2`. Needs `Key` to keep
    Shift beside a character for send-keys only, which binds must not see.
  - tmux's C-H / C-A (Ctrl with an upper-case letter alone) and `S-Tab` are keys
    no terminal tmxr reads sends: ttyr reads xterm's `CSI 27;5;72~` (Ctrl+h with
    Caps Lock on) as Ctrl+h with Caps Lock, and Shift+Tab is BTab; so a bind on
    them never fires. tmux 3.6 differs for C-H: it reads xterm's `CSI 27;5;72~`
    as C-H, so Ctrl+h with Caps Lock fires a C-H bind there and not C-h's, where
    tmxr fires C-h's (`known_divergences.toml`,
    `caps_lock_ctrl_letter_from_an_xterm_terminal_fires_ctrl_h`; run against
    tmux 3.6 and 3.8, which diverge the same way). `keyboard::needs` files them
    with the kitty keys, so `list-keys` marks them `# needs kitty keys` for
    legacy and xterm-tier clients, though a kitty terminal cannot send them
    either. `send-keys` sends tmux's bytes for them.
  - tmxr tracks no application keypad mode (DECKPAM) in a pane, so the keypad's
    keys always go as tmux's table has them for a pane not in it (`KPEnter` a
    newline, `KP1` a 1); tmux sends `ESC O M`, `ESC O q`, … to a pane in it. Not
    checked by the oracle.
  - tmux 3.6's send-keys types a key's name as text when it cannot send the key
    to the pane (`send-keys C-#` types `C-#`, `C-KP1` types `C-KP1`; run by
    hand, 2026-11-10); tmxr sends nothing for `C-#`, as HEAD did, and sends `1`
    for `C-KP1` at extended-keys off.
  - Keypad keys with a modifier differ from tmux 3.6 (step 7's review, run side
    by side 2026-11-10): `M-KPEnter` is `ESC \n` in tmux at every level, and
    `ESC \r` / `CSI 27;3;13~` in tmxr; `M-KP1` at level 2 is `ESC 1` in tmux and
    `CSI 27;3;49~` in tmxr; `S-KPEnter` at level 0 is `\177` in tmux and `\r` in
    tmxr (`encode.rs`'s keypad arm). tmux's level-2 bytes for `C-KP1` and
    `C-KPEnter` are its internal key code, not copied.
  - `send-keys -K` differs from tmux 3.6 for words that are not tmux key names:
    tmux types each character into the client's key table (`-K F13`, `Pause`,
    `ctrl+c`, `<C-b>`, `hello`), where tmxr takes every name style as one key
    and refuses `-K hello` ("unknown key", as HEAD did). Deliberate so far, for
    kitty and hjkl names to work there; not in `known_divergences.toml`.
  - `Key::from_tmux_name` misses names tmux 3.6 reads, all missed before step 7
    too: `Any` and `User0` (tmux sends nothing; tmxr types the word), `0x41`
    (tmux sends `A`), and the `[NUL]`-style C0 names; and it takes `F01` and
    `F+1` as F1 (through `u8::from_str`), where tmux types them.
  - `keys_without_legacy_form_need_extended_mode` (`tmxr-term`'s `encode.rs`
    tests) now also pins `C-;` as `;`, a key with a legacy form; its name no
    longer says all it checks.
  - Not covered: `command-prompt -k`, menu and choose-tree keys with the new
    names, and copy-mode tables bound by kitty names have no test of their own
    (they go through the same `Key` parsing and printing). Nothing was run on
    Windows or macOS by hand.
- **`terminal-features` and `extended-keys` take effect at once, unlike
  tmux's.** tmux reads `terminal-features` only as a client's terminal is set up
  (`tty_term_create`), and sends `Dseks` only as a client leaves, not when
  `extended-keys` goes `off`. tmxr decides each client's tier again whenever
  `terminal-features` or `kitty-keys` changes (`Server::decide_keyboards`), as
  the plan's options section asks for `extended-keys` and `kitty-keys`.
  Deliberate; the oracle checks neither change on an attached client.
- **tmux 3.8 asks a terminal it does not know by name for modifyOtherKeys too**:
  run by hand against tmux 3.8 (the local one, 2026-11-10), the oracle's
  terminal answering XTVERSION as `WezTerm 20240203` was sent `CSI > 4 ; 2 m`;
  tmux 3.6, which the oracle pins, sends it only to the names in
  `features::named_by_version` and `named_by_secondary`. Not read in 3.8's
  source; check when the oracle moves to a newer tmux.
- **tmux reads DA2's terminal type as a `char`; tmxr reads the number.**
  `tty_keys_device_attributes2` keeps each parameter in a `char` (`p[32]`), so a
  type past 255 wraps (333, say, is read as 77, mintty) where
  `features::named_by_secondary` takes only 77, 84 and 85 themselves. Not copied
  on purpose: no terminal is known to answer such a type, and the wrap is an
  accident of tmux's storage. Found by reading tmux 3.6's `tty-keys.c`.
- **Considered and declined: `usstyle` under `terminal-features`.**
  `Server::client_underline_styles` keys on `TERM` against its own list of
  terminals, standing in for terminfo's `Smulx`, which tmxr does not read;
  tmux's default `terminal-features` gives no terminal `usstyle`, so moving the
  list there would change what `show -s terminal-features` prints from tmux's,
  and the oracle compares it. tmxr reads every tmux feature name in an entry
  (`features::FEATURES`) and acts on `extkeys` alone.
- **Not verified by hand in a real terminal.** The xterm tier is tested against
  the e2e harness's terminal answering XTVERSION and against tmux 3.6 through
  the oracle; not yet in xterm, foot (which speaks kitty's protocol, so is xterm
  tier only under `kitty-keys off`), mintty or iTerm2.
- **xterm's Meta and the reader's kitty flag** (2026-11-10, ttyr 05def76):
  - _Declined:_ folding Meta into Alt in `Key::from_event` by `KeyEncoding`.
    kitty sends Meta+Up under its protocol as `CSI 1;33A`, which ttyr tags
    `Legacy` as it does xterm's `CSI 1;9A`, so the encoding cannot tell kitty's
    Meta from xterm's. The client folds instead (`Keys::read_meta`, through
    `tmxr_command::keys::xterm_meta_as_alt`), by whether its reader took the
    protocol to be on as it decoded each key.
  - The client tells its reader the protocol is on or off as it pushes or pops
    flags: for the server's `KeyboardFlags` through `Input::set_kitty_keyboard`,
    which the input thread applies before its next read, and in
    `Guard::hand_over` directly, with the thread paused. Keys the terminal sent
    before it switched but read after are decoded under the new setting. Keys
    the reader had already decoded and queued when it is told (those after DA1
    in the same read as a hand-over's probe answers, say) were decoded under the
    old setting and are folded under the new one. Only a key with modifier bit
    8, or kitty's Meta, reads differently for either.
  - A hand-over whose probe times out (no DA1 within `PROBE_WAIT`) leaves its
    flags answer to arrive later, through the input thread, which then sets the
    reader to the flags it reports: those `suspend_with` put back, from before
    `Guard::hand_over` popped them. After a pop that turns the reader on again,
    wrongly, until the next push or pop.
  - After `Guard::hand_over` pops tmxr's flags, the terminal is taken to have
    none beneath them (the reader is told off), though a program that ran the
    client with flags of its own pushed would leave them on. Not seen; the
    probe's answer would say so, but it comes before the pop. A hand-over that
    pops nothing leaves the reader as the probe's answer set it, as attaching
    does. Not covered by a test that fails without it: the pty fixture's
    terminal has no flags of its own for an answer to differ from.
  - A kitty-form key with a modifier bit of 16 or above (kitty's Meta, 32)
    decoded while the reader takes the protocol to be off has its Meta folded
    into Alt too. Only a terminal sending kitty's forms unasked would do that.
  - The Windows client reads through ttyr too, and under Windows Terminal (VT
    input) folds xterm's Meta as on Unix; a console key record carries no Meta.

## Plan 18's kitty encoder (2026-11-10)

- **A text key's release under flag 2 follows kitty, not the spec's prose.** The
  spec says a key that types text has no event types without flag 8; kitty's own
  encoder (`key_encoding.c`, `encode_key`) still reports its release
  (`CSI 97;1:3u`) under flag 2, and `tmxr-term`'s `encode::kitty` does as kitty
  does, so a game under flags 1 and 2 does not see `w` stuck down. Kitty's
  Escape release under flag 2 alone, which it sends as a second Escape, is not
  copied: tmxr sends nothing. Decided while building step 6; the owner may
  prefer the spec's letter.
- **A legacy client's press is released at once for a flag-2 pane**, where the
  plan first said it got no release (`server::releases`, `key_reached`). The
  pane's `CSI ? u` reports flag 2 whichever client types, so a release never
  sent is a key stuck down; the brief for step 6 asked for the made release.
  Plan 18's fallback text now says so.
- **No e2e test sends a release to a popup.** A popup's program gets releases as
  a pane's does (`Reached::Popup`, `Popup::send_key`); `kitty_keys.rs` covers
  panes only. A test needs `display-popup` running the key-log fixture.
- **A kitty-encoded Escape is still held for `escape-time`.** A terminal under
  flag 1 sends Escape as `CSI 27u`, which cannot be the start of an Alt chord,
  yet `escape_time` (`server/input.rs`) holds any lone Escape, so a key typed
  within `escape-time` after it still gets Alt. Older than step 6, as tmux holds
  its own Escape. Its release (flag 2) waits with it, so a program never gets
  the release before the press, and none where it became Meta.
- **Toggling synchronize-panes while a key is held doubles a release.** A press
  reaches `[1]`, a repeat after synchronize-panes goes on reaches `[1, 2]`, and
  `key_reached` keeps both `Reached::Panes` entries as they differ, so pane 1
  gets the release twice. Merging pane lists would fix it. Found by review; not
  tested.
- **Under flag 2 a held Escape's repeats become fresh presses.** `escape_time`
  (`server/key_timing.rs`) holds a Repeat of a lone Escape as it holds a press,
  so each repeat goes out as a new Escape press, and the program sees several
  presses and one release. Found by review; not tested.

## Fuzzing (plan 20, 2026-11-28)

- **`resurrect` was not shown to catch a planted bug.** Its only parser is
  serde's derive on `resurrect::Save`, with nowhere to plant one by hand; the
  other targets each were (a panic planted in the code they reach, found within
  a minute, removed). A target that went further (`load_layout`, or applying a
  save to a server) would need those made public or a server without panes.
- **Two-byte triggers are slow to find in some targets.** A panic planted on
  `QZ` was not reached within 60 s by `proto_frame`, `config_toml` or
  `splitters` (a one-byte trigger was, at once), so the short run on each push
  finds only shallow faults there; the nightly run is where depth comes from.
  `config_toml` is the slowest (about 300 runs a second, a temporary file per
  run and the defaults merged each time).
- **ttyr's fix is unreleased.** ttyr's `ESC O` digits fix (found by its
  `chunking` target) is on its main branch; tmxr picks it up with ttyr's next
  release.
- **ttyr: a win32-input-mode repeat count makes up to 65535 events from one
  record**, by design; its fuzz targets stop checking after a cap of events, and
  whether ttyr should cap the count is in ttyr's backlog.
- **vt1k: wide characters left without a second half after rewrapping through
  one column**, and a combining character without autowrap: in vt1k's backlog,
  awaiting a decision; its `parser` target checks around them.
- **The nightly fuzz run has been red since at least 2026-11-30** (found
  2026-12-12; `gh run list --workflow Fuzz --branch main`), on findings nobody
  has looked at yet:
  - `command_line` hits libFuzzer's timeout (the workflow's `-timeout`) on every
    nightly run and on pushes. Each run uploads the slow input as
    `fuzz/artifacts/command_line/timeout-*`; `cargo fuzz tmin` on it should give
    the smallest input that makes the parser slow.
  - `format_expand` hits the same timeout on some nights (the 2026-12-11 run).
  - `layout` failed its round-trip assertion in the fuzz crate's `src/lib.rs`
    once (the 2026-11-30 run): a two-pane horizontal layout came back with the
    second pane one column narrower and one further right than it went in. Not
    reproduced since; the run's artifact has the input.

  Unverified whether each is a real slowness or wrong-output bug or a harness
  problem; each needs its artifact replayed locally.

- **The `config_toml` seed `fuzz/seeds/config_toml/defaults` is a stale copy of
  `crates/tmxr-config/defaults.toml`** (found 2026-12-12): it still has
  `rgb-colour = "on"` and no `glyphs`. Nothing keeps the two in step, so the
  seed drifts with every new option; either refresh it from `defaults.toml` or
  have a test compare them.
- **vte's split UTF-8 bug**: reported upstream already (alacritty/vte#173, fix
  in #174, unreleased on 2026-11-28); vt1k works around it, and its backlog says
  when to drop the workaround.

## CI job scoping and holder review (2026-11-28)

- **Considered and kept: "choose jobs" needs cargo on every event.** Its
  self-test reads the real workspace through `cargo metadata`, on tags too,
  relying on the `ubuntu-latest` image's preinstalled rustup (the job sets up no
  toolchain). Kept: if cargo is ever missing, every check job is skipped and
  `tag-release-status` turns red, so it cannot pass silently. Running the
  workspace case only on pull requests would remove the dependency on tags.
- **A `-S` socket's mode depends on the umask until `chmod`** (found reviewing
  the holder proof of concept; `tmxr-proto` `socket.rs`, not changed by it).
  `Endpoint::bind` sets `0600` after binding, and `listen` checks the directory
  only for label sockets, so a `-S` path in a shared directory is briefly open
  to whatever the umask allows. Holder endpoints (plan 19) live in the private
  `tmxr-<uid>` directory, which covers them; a `-S` server socket is not.
  Unverified by a probe.
- **Windows: the owner-only pipe DACL's `OW` may not be the user** (same review,
  `socket.rs`). `OW` is Owner Rights; with no owner in the descriptor the pipe's
  owner is the token's default owner, which for an elevated administrator is
  usually the Administrators group. Read from documentation, not tested. Plan 19
  phase 3's SID-named pipes and peer checks are the fix for holders; the
  server's own pipe would need the same.
- **The handoff job's "Provide unzip on Windows" step is a workaround**
  (2026-12-12). The `windows-latest` image dropped `unzip`
  (actions/runner-images#15504, open), and `rhysd/action-setup-vim` runs it to
  unpack Neovim, so the step puts an `unzip.cmd` shim in front of `PATH` that
  calls Windows' `tar.exe`. Remove it once the image ships `unzip` again or the
  action stops needing it. `pkg/windows/fetch-conpty.sh` and the hjkl install
  step extract through pwsh instead and need nothing back.
- **A `workflow_dispatch` of `ci.yml` on a branch still fails its build jobs**
  (found 2026-12-13, running the abuild fix on a work branch): the release build
  jobs name their archives after the ref, so a branch with a `/`
  (`ci/alpine-abuild-3.18`) fails every build at `tar` (no such directory). The
  publish jobs are now gated on a `v*` tag ref, so a dispatch from a branch
  publishes nothing and has no red `Publish GitHub Release`. Work branches named
  without `/` are the workaround; the fix is to sanitize the ref in archive
  names.

## CI on the shared actions (2026-12-14)

- **The AUR, Homebrew and Scoop jobs are still hand-written in `ci.yml`**
  (`aur-bin`, `brew-tap`, `scoop-bucket`). kryptic-sh/actions has no action for
  them yet (its phase 03: `aur-bin`, `brew-tap`, `scoop-bucket`). They keep
  their own steps, now gated on `publish-crates` and `alpine` and run in
  `environment: release`; swap them for the shared actions once those are
  tagged, keeping the `pkg/aur`, `pkg/homebrew` and `pkg/scoop` templates the
  actions would read. Their `curl -sL` of the `.sha256` files has no `-f`, so a
  404 page's first word becomes the checksum, which the non-empty test accepts;
  the shared actions replace that step.
- **`rust-setup` is used on the Linux-only jobs only** (`fmt`, `fuzz-replay`,
  `oracle`, `publish-crates`, `rehearse-release`). The matrix jobs that include
  macOS or Windows (`clippy`, `test`, `leak-guard`, `smoke`, `socket-acl`,
  `handoff`, `build`) and the Windows-only ones (`test-conpty`, `pipe-acl`) keep
  `actions-rust-lang/setup-rust-toolchain`, `rustup update` and `rust-cache`:
  the action's README says Linux runners only, and its `resolve-toolchain.sh`
  hands a POSIX-style directory (`/d/a/...`) to `setup-rust-toolchain` on
  Windows, unverified there. Move them once kryptic-sh/actions supports macOS
  and Windows.
- **`install-packages` gates nothing and is not in `tag-release-status`** (found
  2026-12-14, pre-existing): no release job needs it, so a `.deb` or `.rpm` that
  fails to install can ship from an otherwise green tag. Fix: add it to
  `github-release`'s `needs` and to `tag-release-status`'s.
- **`tag-release-status` runs only on a `push` of a tag** (pre-existing), so a
  release re-run by a `workflow_dispatch` from a tag gets no verdict job. Fix:
  drop the `github.event_name == 'push'` test from its `if`, once the
  `workflow_dispatch` re-run of a release is settled.
- **A full re-run of a release fails at `github-release` on purpose.** The job
  does not set `overwrite`, so once it has succeeded, a re-run of the whole
  workflow or a `workflow_dispatch` from the tag fails there, before the crates,
  the Alpine package or the package channels run, rather than replacing
  published binaries and `.sha256` files with rebuilt ones under the same
  version (which would break the AUR, Homebrew and Scoop checksums). A failed
  first run leaves no release (the action creates it as a draft and deletes it
  on failure), so recover a release with "Re-run failed jobs", which does not
  run a green `github-release` again. Unverified against a real re-run.
- **tmxr's `release` environment holds no secrets yet**: the jobs that use it
  fall back to the repo and org secrets. The owner sets `CARGO_REGISTRY_TOKEN`,
  `AUR_SSH_KEY`, `BREW_SSH_KEY` and `SCOOP_SSH_KEY` in it with
  `gh secret set <NAME> --env release -R kryptic-sh/tmxr`.

## Pane holders, plan 19 phase 2: parked (2026-11-29)

- **The tmxr-term snapshot slice is parked on branch `park/holders-snapshot`**
  (12ae0d7; four commits on `main` 6fc8486: the move to vt1k 0.2.2, the
  input-mark fix with its CHANGELOG entry, `Emulator::is_idle` / `snapshot` /
  `from_snapshot` in `crates/tmxr-term/src/emulator/snapshot.rs`, and the
  `snapshot_load` / `snapshot_roundtrip` fuzz targets with seeds, regressions
  and the golden snapshot). Two review rounds sent it back and every finding
  from both is fixed; one Windows-only test expectation was then fixed too
  (`a_snapshot_waits_for_the_output_to_be_idle` assumed the escape splitter is
  in use; it now runs each case split and unsplit). Left to do: the full gate on
  12ae0d7 (workspace nextest, per-commit `cargo metadata --locked` for both
  manifests and `cargo check -p tmxr-term`, 60 s of each snapshot fuzz target),
  a Windows nextest of tmxr-term on both ConPTYs (for the bundled one, the
  ConPTY files go beside the test exe, which cargo 1.100 puts under
  `target/debug/build/tmxr-term/<hash>/out/`), a third review round, then merge.
  The older branch `holders-snapshot` (80abf8b) is a superseded copy pushed for
  a Windows run; delete it once the parked branch lands.
- **`Emulator::snapshot(&self)` clones the screen to see a pending rewrap**,
  since vt1k only offers `take_reflow(&mut self)`. vt1k's next release is to add
  `Screen::pending_reflow(&self)` (written, unreviewed, on vt1k branch
  `park/alt-screen-fixes` a5779f8 with the fix below; see vt1k's backlog);
  switch to it then.
- **vt1k's `alternate_off` drops the rows its deferred resize loses** (vt1k
  0.2.2 calls `resize_normal(size, |_| {})`), so with reflow on, history lines
  lost when the alternate screen closes after a resize never reach tmxr's
  `dropped` count, and prompt marks and history times can drift. Found by
  reading; a fix is parked, unreviewed and with its gate not re-run, on vt1k
  branch `park/alt-screen-fixes` (a5779f8), as 0.2.3 material. tmxr needs that
  vt1k release, then a test of its own.
- **The alternate screen re-stamps history times** (existing behaviour, seen
  while writing the snapshot): entering it truncates the history times and
  leaving it stamps every history line with the current time, so `[1, 1, 0]`
  became `[1795929296, 1795929296, 0]` in a probe. tmux keeps them.
- **CI never shows tmxr-term's unit tests the bundled ConPTY.**
  `bundled_conpty()` (`emulator.rs`) looks beside `current_exe()`, but the
  `test-conpty` job runs `fetch-conpty.sh target/debug`, while test binaries
  live elsewhere: `target/debug/deps`, or with cargo 1.100's build-dir layout
  `target/debug/build/<pkg>/<hash>/out/` (found on Windows 11 by the Windows
  tmxr session). So passthrough and rename paths never run against the bundled
  ConPTY in CI. The fix has to place the files beside each test binary as found,
  not in a fixed path.
- **The fuzz crate does not build on Windows**
  (`LNK1561: entry point must be defined` for every target: libfuzzer-sys
  provides `main` only where it is supported), so the replay of seeds and
  regressions is Linux-only, as CI runs it.
- **Flaky: `overlays::choose_tree_t_starts_from_its_target`** (e2e) failed once
  at its 30 s timeout under load (load average about 7) and passed on retry,
  2026-11-29, on a tree that did not touch it. Not reproduced.

## Dependencies waiting on a breaking bump (v0.18.0 cut, 2026-12-13)

The cut's `cargo update` left these at the versions the manifests allow; each is
its own change, with the code it needs:

- **hjkl 0.47.0** (`hjkl-clipboard`, `hjkl-config`, `hjkl-layout`,
  `hjkl-picker`, `hjkl-picker-tui`, `hjkl-xdg`; tmxr is on 0.46.0).
- **vt1k 0.2.2** (tmxr is on 0.1.1): the move is part of the parked
  `park/holders-snapshot` slice above.
- **windows-sys 0.101.0** for tmxr's own crates (they pin 0.61.2). Some
  dependencies (`anstyle-query`, `anstyle-wincon`, `dirs-sys`, `termina`) now
  resolve to 0.101.0, so Windows builds compile both; moving tmxr to 0.101.0
  would leave one.

## Decisions waiting on the owner

- **Require `CI result` on `main`** (raised 2026-11-28, with PR job scoping).
  `ci.yml`'s `ci-result` job ("CI result") fails unless every job the scope
  chose succeeded, so it is the one check a branch protection rule or ruleset
  would require. `main` has no protection today and the owner pushes to it
  directly; requiring the check only gates pull requests, and a rule that also
  blocks direct pushes would change that workflow. Options: leave it unrequired,
  or add a ruleset requiring `CI result` for pull requests only.
- **The command prompt's Tab completion menu against tmux 3.8** (parked by the
  owner 2026-11-27, to discuss later). tmux 3.8's `prompt.c` knows only the
  `command` and `search` prompt types (no `target` / `window-target`, so
  `command-prompt -T target` is an error there) and completes command names
  inline, underlined, with no menu and no session or window names. tmxr keeps
  3.6's menu and prompt types meanwhile; the corpus cases for them (every
  `prompt_tab_*` and `command_prompt_tab_completes_as_tmux`) are in
  `known_divergences.toml`, marked `tmux 3.8: no Tab completion menu`. Options:
  keep the menu as a deliberate difference (no work), or follow 3.8 (remove the
  menu and the target types from `overlay/prompt.rs`, add inline completion;
  medium, and it drops a feature).
- **tmxr sets no `TERM_PROGRAM`** (_read_ by the slice-3 reviewer): tmux sets
  `TERM_PROGRAM=tmux` and `TERM_PROGRAM_VERSION` in every pane (`environ.c`), so
  a pane started from WezTerm says WezTerm in tmxr and tmux in tmux; programs
  that key features off `TERM_PROGRAM` then talk to WezTerm as if directly. tmxr
  also sets `TMXR` rather than `TMUX` (`docs/plan/06-keys-and-bindings.md`), and
  since 2026-11-02 answers XTVERSION as `tmxr <version>`. Options: set
  `TERM_PROGRAM=tmxr` (consistent with XTVERSION; programs know no "tmxr"),
  `TERM_PROGRAM=tmux` (programs treat it as tmux, as `TMXR` deliberately
  avoids), or leave it inherited.
- **Synchronized updates are asked for, not configured**
  (`terminal::probe_sync`): at its first attach a client sends DECRQM for mode
  2026 and DA1 and reads the answers straight from the terminal (up to
  `PROBE_WAIT`, which only a terminal that answers neither waits out); where
  mode 2026 is known it wraps each frame from the server in `CSI ? 2026 h` / `l`
  (`Guard::write_frame`). This goes beyond tmux, which sends them only where
  terminfo or `terminal-features` says so (decided by the owner, 2026-10-21).
  Keys typed in the few milliseconds the probe reads are read by it and lost.
  Windows' client does not ask (its console hands over input records). Tested
  end to end against the harness's terminal answering DECRQM. Alacritty 0.17
  answers the probe with `CSI ? 2026 ; 2 $ y` then DA1 `CSI ? 6 c` (2026-10-21),
  so the client turns them on there, and its frames looked right in the
  screenshot above; tearing without them was not compared.
- **The local clipboard follows the copying client** (`clipboard::Local`): the
  display and SSH variables come from that client's environment, or the attached
  client last typed in, and on Linux and the BSDs each copy runs
  `tmxr __clipboard`, which holds the selection until the next copy stops it or
  the server is gone. Seen on Hyprland (2026-10-20): a server started without
  `WAYLAND_DISPLAY` copied to the Wayland clipboard through an attached client
  (the build before this copied nothing), one helper at a time, gone within its
  second once the server was. On X11 (2026-10-21, a client with only `DISPLAY`,
  the Xwayland of a Hyprland nested in `kwin_wayland --virtual`): the helper
  owned the X `CLIPBOARD` and an X11 client read back what `set-buffer -w`
  copied; the helper was gone after `kill-server`. Across a compositor restart
  (2026-10-22, the nested Hyprland killed and started again, a client attached
  in Alacritty each time): the helper whose compositor went stays, idle (no CPU
  over 5 s) and holding nothing, until the next copy stops it, which then
  reaches the new compositor; a helper could instead end when its connection
  does, which hjkl-clipboard does not report. With no client attached a copy
  (`set-buffer -w` from a script) reaches no local clipboard: the helper gets
  the server's environment, not the command client's. Not tested in CI, which
  has no display; nor the macOS and Windows arms (they set the clipboard in the
  server, as before). A selection another program takes over leaves the helper
  running, holding nothing, until the next tmxr copy. Idle cost: none while it
  holds a copy (2026-10-22, nested Hyprland, context switches over 10 s: 0.0 a
  second with hjkl-clipboard 0.43.4, 19.9 with 0.42, whose Wayland thread polled
  every 50 ms; the helper's own thread sleeps on Linux, `wait_for_server`,
  `PR_SET_PDEATHSIG`). hjkl-clipboard sends X11 INCR chunks 2 ms apart, as
  Hyprland 0.56's XWayland bridge loses chunks sent back to back
  (hyprwm/Hyprland discussion 16612).
- **CSIs and modes vt1k makes as tmux, where vt100 did not** (moved from tmxr's
  own pre-parser, `modes::ModeSplitter`, into vt1k on 2026-10-24/25, which now
  splits out only `ESC c` and the colour OSCs): DECSCUSR (its shape kept over a
  full reset), SCP / RCP and REP (only right after a printed character, as
  tmux's; `rep_scp_and_rcp_as_tmux`); HVP and HPA were vt100's own since 0.18.
  btop's boxes, which broke for want of HVP (vt100 0.16), matched tmux 3.8 on
  every row by their box-drawing cells (2026-10-20, 120x40, Linux). Not
  compared: btop's colours (`capture-pane -e` differs run to run with its live
  graphs). SCP / RCP save the attributes too, as tmux's `input_save_state` does.
  HT, CBT, HTS (`ESC H`) and TBC (`CSI g`) use the tab stops vt1k keeps as tmux
  does (compared by `tab_stops_as_tmux` and `tab_stops_reset_as_tmux`), where
  vt100's were fixed every 8 columns. CHT (`CSI n I`) is ignored, as tmux 3.8
  ignores it (probed the same day). The scroll region is kept by vt1k as tmux
  keeps it (compared by `scroll_region_as_tmux` and
  `scroll_region_kept_across_screens_as_tmux`): one for both screens; a region
  of fewer than two rows is ignored; and IL / DL outside it move the rows from
  the cursor to the bottom (compared by
  `lines_inserted_and_deleted_outside_the_region_as_tmux`), including tmux's IL
  there of as many rows as are left changing nothing. Origin mode goes across a
  screen switch with the region; not compared with tmux.
- **Mouse use as in the owner's tmux config** (asked for 2026-10-11). The tmux
  compatibility oracle (`crates/tmxr-compat-oracle`, `corpus/mouse.toml`) drives
  a tmux 3.6 client and a tmxr client with the same SGR mouse events in CI and
  compares the results: click focus, drag to copy, double and triple click (and
  the keys two clicks send), the wheel into and out of copy mode, border drags,
  clicks and the wheel on the status line, the right-click menu and middle-click
  paste all match. Its first runs found the wheel scrolling as it entered copy
  mode and the binds missing tmux's alternate-screen and copy-mode conditions,
  fixed. Menus take the mouse as tmux's (`Menu::mouse`, from `menu_key_cb`),
  checked by the oracle's menu cases. Tried by hand in Alacritty 0.17
  (2026-10-22, an X11 Alacritty on the Xwayland of a Hyprland nested in
  `kwin_wayland --virtual`, driven by `xdotool` there; `wlrctl`'s virtual
  pointer moves Hyprland 0.56's cursor but its buttons and wheel reach no
  client): clicks focus panes, the wheel enters copy mode, `q` leaves it, double
  and triple clicks copy a word and a line, a drag copies its text, a border
  drag resizes, and a middle click pastes. It found a right click's menu closing
  at once: the press and release came in one read, and tmxr gave the release to
  the menu the press had opened, where tmux's `server_client_handle_key` gives
  an overlay only input that arrives once it is open
  (`a_right_tap_keeps_the_menu_it_opens`; the oracle's `click` writes the two 80
  ms apart, as a deliberate click, and tmux closes the menu then). The client
  now sends what it reads together as one message (`ClientMsg::Input`,
  `Server::inputs`) for that; tmxr's prompts and pickers still take keys read
  with the key that opened them, where tmux's prompt does not (its modes do), so
  a command typed in one go reaches the prompt.
- **tmux default binds**: all of tmux 3.6's 267 are bound (compared with its
  `list-keys`, 2026-10-11) except the 18 digit binds (`1`-`9` in vi, `M-1`-`M-9`
  in emacs) that open a "(repeat)" prompt, declined: tmxr's copy mode takes
  counts directly (`5j`). One differs on purpose (the owner, 2026-11-18):
  `MouseDown1Status` opens the session picker on the `sessions` user range the
  default `@status_session` puts on the session's name, and is tmux's
  `switch-client -t =` everywhere else.
- **Picker mouse, what it does not do**: a click picks a row (as `Enter`) or
  hits `[X]`, on the left button's release; the wheel, a right click and a click
  on the query row do nothing, and the preview under a window picker takes no
  clicks. `[X]` is left off a box narrower than `PICKER_CLOSE_MIN_WIDTH`.
  Checked by `the_session_picker_opens_closes_and_picks_with_the_mouse` (Windows
  run only locally; CI covers the rest).
- **Scrollbars** follow tmux 3.6 (`layout_fix_panes`, the slider formula,
  `window_copy_scroll1`), checked against tmux's pane sizes.
- **Option scopes** follow tmux 3.6: global, per session, per window and per
  pane (`cmds::scoped`, checked against a running tmux by
  `corpus/options.toml`). Still different:
  - **Global window user options exist at run time only**
    (`Config::window_user`): the config file's `[options]` are the global
    session ones, so `--import-tmux-conf` puts a `set -wg @x` line there, and
    `customize-mode` lists only the session ones (its Enter writes
    `set-option -g`, which would set the other table).
  - **Fewer server options**: `show -s` lists the ones tmxr has
    (`cmds::options::SERVER_OPTIONS`).
  - **Array options** (`tmxr_config::Array`, checked against tmux 3.6 by
    `corpus/options.toml`): `update-environment` and `status-format`; tmux's
    others (`command-alias`, `user-keys`, `pane-colours`, `codepoint-widths`)
    are options tmxr does not have. `terminal-features`, a server array, is kept
    apart (`Config::terminal_features`, set and shown by
    `cmds::options::set_terminal_features` and `server_option_lines`); an
    emptied one shows in `customize-mode` as its bare name, whose Enter
    (`set-option -g terminal-features`) is refused as tmux refuses it
    (`empty value`). The config file keeps it as a list, so `--import-tmux-conf`
    leaves out a `set -g update-environment[3] X` line (an unknown key there),
    and a `set -s terminal-features[N] X` line likewise (`file_key` in
    `tmxr-config`'s `import.rs` knows no indexed name; a whole or `-a` value
    imports), and `customize-mode` shows it as one value, all items joined,
    whose Enter sets the whole array. `set -g x[i] value` on an option that is
    not an array errors as tmux's (`not an array`), and an index that is not a
    number as tmux's `ambiguous option`, whatever the name (`-q` silences it);
    tmux also takes `[ 1]` as item 1 and wraps an index past `u_int` (its `%u`
    parse), where tmxr refuses both.
  - **Pane commands refresh on one timer**: each client's status line redraws at
    its session's `status-interval`, as tmux's, but the foreground commands
    behind `#{pane_current_command}` and automatic window names refresh at the
    shortest one any session has, at least each second (`Server::tick`); tmux
    renames on its own timer, not the status line's.
  - **A linked window reads the first session holding it** for its session
    options (`Server::window_session_options`: `default-shell` for its panes,
    say); alerts do read each session's own `*-action` and `visual-*`.
  - **Resurrect does not save session options** (tmux-resurrect does not
    either): a restored session has only the global ones.
  - **Hooks in `show-options -H` and `show-hooks`** (`scoped::show_hooks`,
    checked against tmux 3.6 by `corpus/options.toml`): in tmux's table order,
    the global tables listing every hook (the unset ones bare) and the others
    only the hooks set, each command re-parsed as tmux prints it; the global
    session table leaves out the one hook tmxr does not fire (`after-queue`;
    known divergence `show_hooks_g_lists_the_hooks_tmxr_fires`).
  - **`show-options` quoting is tmux's, quirk included** (`escape_arg`, from
    `args_escape`): a value with a `"` and a backslash but none of ` #';${}%` is
    single-quoted with the backslash doubled, which reads back doubled, in tmux
    as in tmxr. Kept to match tmux's output. Octal escapes that are not valid
    UTF-8 become U+FFFD when read (`tokenize::escape`); tmux keeps the raw
    bytes.
  - **Notification hooks follow a change, not the call that made it**
    (`notify::Watched`): after each event (and each tick) the server compares
    session and window names, each session's current window and windows, each
    window's active pane, layout and size, each pane's mode and title and each
    client's session and size with what it saw last, and queues
    `session-renamed`, `session-window-changed`, `window-linked` / `-unlinked`,
    `window-renamed`, `window-pane-changed`, `window-layout-changed`,
    `window-resized`, `pane-mode-changed`, `pane-title-changed`,
    `client-session-changed` and `client-resized`. So a hook fires once per
    event however many times the thing changed in it (`select-layout` fires
    `window-layout-changed` twice in tmux 3.6, once in tmxr), and a change made
    by a hook's own commands fires nothing. Which action fires which hook was
    compared with tmux 3.6 on 2026-10-18
    (`state_changes_fire_tmuxs_notification_hooks`). `command-error` runs for a
    command that fails as it runs, from a command client too, and not for one
    that does not parse (tmux 3.6, 2026-10-18: `select-window` and `kill-pane`
    at a missing target each fired it once, an unknown command none); an earlier
    note here said tmux fired none for a client's failed command line, which
    that probe contradicts.
  - **Synchronized input skips panes as tmux's does** (`input_targets`, from
    `window_pane_copy_key`): in a mode, dead, or hidden by a zoom. The copy mode
    and zoom cases were compared with tmux 3.6 (2026-10-14); they and the
    clock-mode case are tested end to end, each shown to fail without its check.
    The dead-pane case is not tested: a dead pane has no program to read input,
    so nothing shows whether it was sent.
- **A pane made taller takes rows back from the history** as tmux 3.6's
  `screen_resize_y` does, through vt100 0.18's `set_size`
  (`growing_takes_back_the_rows_a_shrink_pushed_as_tmux_does`). Still different:
  tmux takes back only the rows scrolled since the screen was last cleared
  (`hscrolled`, which `CSI 2 J` and `clear-history` reset), vt100 any row its
  history has; and once the history has dropped rows at its limit, vt100 brings
  blank rows back in their place, where tmux brings none. Neither is compared
  with tmux. A row taken back keeps its history time
  (`a_line_the_screen_takes_back_keeps_its_time_as_tmux`), until it scrolls back
  in or a full reset, and a row a shrink pushes in takes none
  (`a_line_a_shrink_pushes_into_the_history_has_no_time_as_tmux`); tmxr keeps it
  through anything else done to the row (an erase, a line inserted above it),
  which tmux's grid may not (not compared).
- **Windows: a pane's program may read one stray F3 at start** (_guessed_, not
  reproduced). CI's bundled-ConPTY job (2026-11-04) saw `^[OR` reach the program
  in the oracle's `a_program_not_asking_gets_no_mouse_with_the_mouse_off`, now
  `windows = "never"`; locally it passed 3 of 3, as did a copy with no mouse
  steps. portable-pty 0.9 creates each ConPTY with
  `PSEUDOCONSOLE_INHERIT_CURSOR`, so a new pane's ConPTY asks `ESC[6n` and
  waits; tmxr answers from the server loop (`p.emu.process` in the
  `PtyEvent::Output` arm of `server/panes.rs`), and a fresh pane's reply is
  `ESC[1;1R`, which a console no longer waiting reads as F3. A loaded server
  answering late would give exactly this. Not confirmed; if it recurs, check
  whether the reply came after ConPTY's wait. A fix to weigh: answer the startup
  DSR from the pane's reader thread.
- **Windows: an Enter sent before the shell's first read can stall**
  (2026-10-10). Probing with the real binary, `new-window -d` then at once
  `send-keys 'echo markN' Enter`, about 1 in 100 cmd panes showed the text but
  never ran it; one more Enter then ran the line and gave an extra empty prompt,
  so the first Enter had reached ConPTY and was held there until more input
  arrived. Rates varied with load (later rounds of 240 showed none, with the
  keys in one write or two), so the cause is not pinned beyond "ConPTY, before
  the shell reads". The e2e tests that type into a new pane wait for its prompt
  first (`Tmxr::wait_prompt`);
  `environment_commands_set_show_and_reach_new_panes` failed this way once.
  Probed again on 2026-11-04 (Windows 11 build 26300, built-in ConPTY): none of
  200 `cmd.exe` panes and 100 of the user's own shell stalled.
- **`a_32_bit_programs_directory_is_read` failed once** (2026-10-10, CI's
  bundled-ConPTY Windows job, run 38044583669): the 32-bit `cmd`'s directory
  read as `C:\Windows\System32` for the whole 20 s. It passed 25 runs in a row
  alone locally. Probable cause, found and fixed the same day: `newest_child`
  took any process naming the pane's pid as its parent, and Windows keeps a dead
  parent's pid in its children while pids are reused, so under a busy parallel
  run an orphan of an older process (a console host, which runs in `System32`)
  could pass for the pane's child. Children created before the pane's process
  are now skipped (`pick_child`, unit-tested). Not confirmed as this failure's
  cause; if it recurs, log which process `current_dir` read.
- **`server-access` coverage**: a second user is exercised by CI on Windows
  (`pipe-acl`), Linux and macOS (`socket-acl`), each shown to fail with
  admission broken. `socket-access` is read at start only (see
  plan/03-protocol.md for why the pipe cannot change). A Windows peer is
  identified through its process, so a client whose process exits between
  connecting and being checked is refused. A label's socket on Unix sits in
  tmxr's private directory, unreachable by other users whatever `socket-access`
  says; `server-access -a` then says to use `-S`, as tmux documents.
- **A pane given no command runs a login shell** (`SpawnSpec::login_shell`), as
  tmux's spawn does, so the machine's login profile runs in it: on macOS
  `path_helper` reorders `PATH` and the prompt gets longer, which broke e2e
  tests in CI (run 39479217254, 2026-10-20); the e2e harness therefore sets
  `default-command` to the shell, and only
  `a_pane_without_a_command_runs_a_login_shell` clears it. Compared with tmux
  3.6 on Arch (`-sh` against `-sh`, the oracle's window 0); macOS's
  `path_helper` effect seen in CI, not compared with tmux there.
- **A removed socket is bound again on SIGUSR1** (`Server::rebind`), as tmux's
  `server_signal` does (`sigusr1_binds_a_removed_socket_again`). Each time
  leaves the previous accept thread waiting on the old socket, which no client
  can reach: interprocess's `Listener` gives no way to wake its `accept`, and
  `shutdown` would not wake it on macOS anyway. The socket directory moved out
  of `$XDG_RUNTIME_DIR` on 2026-10-20, as logind deletes that one at the user's
  last logout (`socket_base`); checked with `Linger=no` on Arch, where
  `systemd-user-runtime-dir stop` removes it. In `/tmp`, Arch's systemd-tmpfiles
  removes a file whose newest timestamp is 10 days old, so the server renews the
  socket's ctime each hour (`Endpoint::refresh`, from `Server::tick`, as tmux's
  `server_update_socket` chmods it); the refresh is unit-tested, the hourly call
  is not observed by any test. A real logout (2026-10-22, Arch, an SSH login to
  localhost as the session): a server started in it kept running once the
  session ended (logind left it `closing`, as `KillUserProcesses` is off by
  default and lingering was off), and answered `list-sessions` on its socket.
  With `KillUserProcesses=yes` logind would end it, as it would tmux's. Not
  tried: macOS's own cleaning of `$TMPDIR`.
- **`display-popup` / `display-menu` gaps.** Placement (`-x` / `-y`, letters,
  numbers and the `popup_*` variables) is transcribed from tmux 3.6's
  `cmd_display_menu_get_pos` and checked against a running tmux
  (`popups_and_menus_are_placed_where_tmux_places_them`). Boxes are drawn as
  tmux 3.6's `screen_write_box` in each of its `-b` line types (checked against
  a running tmux, 2026-10-11). (tmux 3.6 defines no `menu_*` format variables;
  an earlier entry here said it did.) `-k`, `-N` and a `display-popup` on an
  open popup follow tmux 3.6 (`popup_key_cb`, `popup_modify`). Closing a running
  popup kills its command (`Popup`'s `Drop`, as `kill-pane` does). On Windows
  closing the ConPTY ends the program anyway, so removing the kill leaves the
  e2e test green there; on Linux and macOS it is what ends it: without it
  `display_popup_runs_a_command_over_the_panes` failed on both ("the popup's
  command outlived it"; CI run 38060138527, a throwaway branch, 2026-10-10).
- **tmux command shorthand** (requested 2026-10-09: `tmux a` for
  `attach-session` and the like). The lookup works as tmux's does
  (`tmxr_command::table::lookup`): exact name or alias first, then an
  unambiguous prefix of a full name; unit-tested there. Compared with a real
  tmux 3.6's `list-commands` on 2026-10-10 (WSL Ubuntu): all 90 of its commands
  are in the table and all 77 of its aliases match (the comparison was shown to
  catch a changed alias and a missing command). Checked against a running server
  on 2026-10-10: `pipe`, `custom`, `linkw`, `popup`, `resizew` and `lockc`
  resolve, and `displ` is ambiguous as in tmux.
- **Differences from tmux kept on purpose** (considered and declined):
  - `join-pane -p` (and `move-pane -p`) is not taken: tmux 3.6's reads its value
    from `-l` (`cmd_join_pane_exec` calls
    `args_strtonum_and_expand(args, 'l', ...)` under `-p`), so `-p` alone fails
    there and with `-l` it is `-l`. tmxr takes `-l` (`30%` for a percentage),
    and `split-window -p` works.
  - A window cannot be linked twice into the same session (tmux allows it).
    Windows are found in a session by id in many places (`Session::index_of`,
    unlinking, the status line's current window); a second index for the same
    window would make each of those pick one arbitrarily. No one has asked for
    it.
  - `customize-mode` is a picker over the options and binds whose Enter puts the
    setting command in the prompt, not tmux's tree with `d` / `u` keys: it was
    built when typing always filtered. Pickers now open in a normal mode
    (2026-10-17), so tmux's letter keys could be added there; not done, and no
    one has asked. Its `-f` is a text query, not a format filter.
  - Session names may hold dots (asked for 2026-10-12): tmux 3.6 turns a dot in
    `new-session -s` / `rename-session` into `_`. A target without `:` that
    exactly names a dotted session is that session (`target::names_session`); to
    mean window `a`, pane `b` of the current session while a session is named
    `a.b`, write `:a.b`.
- **Ctrl+Enter / Ctrl+Backspace on Windows outside Windows Terminal** become C-j
  / C-h, and Ctrl+Shift+2, Ctrl+Shift+6 and Ctrl+Shift+- (as `@`, `^`, `_` too)
  become C-Space, C-^ and C-\_ (`ConsoleBytes` in `tmxr-client`'s
  `terminal/keys.rs`; C-j and C-h since 2026-10-12, the rest since plan 18 step
  7 kept Shift apart with Ctrl): the console reports the bytes a terminal sends
  for those keys as these chords, so they cannot be told apart, and a real
  Ctrl+Enter in conhost is C-j too. Whether keys come as bytes is guessed from
  `WT_SESSION`. Checked through ConPTY in the e2e tests (raw bytes and
  win32-input-mode events); not tried by hand in Alacritty or VS Code. Telling
  them apart at the source needs to know a record came from a terminal's byte,
  which ConPTY's records do not say (they carry the layout's virtual-key and
  scan codes, as a real key's do).
- **Client flags** (`cmds::session::client_flags`): `-f` takes `read-only`,
  `ignore-size` and `no-detach-on-destroy`, and refuses tmux's others by name:
  `no-output`, `pause-after` and `wait-exit` are control-mode flags, and tmxr
  has no control mode; `active-pane` needs a per-client active pane. `!flag` and
  `refresh-client -f` / `-F` work as tmux's (`!read-only` leaves a read-only
  client read-only). `#{client_flags}` lists only what tmxr keeps: `attached`,
  `focused`, `ignore-size`, `no-detach-on-destroy`, `read-only` and `UTF-8`
  (every client, as tmxr writes nothing else, where tmux's follows the client's
  locale), not tmux's `suspended`. `#{client_tty}` is the client's terminal on
  Unix (`terminal::tty_name`, `ttyname_r`, which no dynamic-analysis tool
  covers: CI runs none, and Miri cannot run the call) and empty on Windows;
  `#{client_name}` is tmxr's client id, where tmux's is the tty (and `-c` takes
  it), not changed: every `-c` target and the e2e tests name clients by id. A
  client is `focused` from attaching, as tmux's, until its terminal reports
  focus out; the terminal is asked for focus reports only with
  `focus-events on`, as tmux's (`ServerMsg::FocusEvents`), and reports that come
  anyway are taken, as tmux's `tty_keys_next` takes them. On Windows the console
  hands over focus records whether asked or not, which ttyr reads with VT input
  off (since ttyr 861f668; crossterm read them before), and ConPTY asks its own
  terminal for them when it starts, so `focus-events off` does not keep them out
  there. Compared with tmux by `client_flags_as_tmux` (flags and
  `refresh-client -f`); the focus reports are not.
- **Pane focus** (`Server::update_pane_focus`, from tmux's
  `window_pane_update_focus`): a pane is focused while it is the active pane of
  a window a focused client shows, and a program that asked (mode 1004) gets
  `CSI I` / `CSI O` when that changes, with `pane-focus-in` / `-out`. tmux
  counts only a popup or a menu as covering the pane; tmxr's pickers are
  overlays too (tmux's are pane modes) but leave the pane focused, as tmux's
  would. Checked end to end on Linux
  (`a_pane_that_asked_is_told_when_it_gains_and_loses_focus`), a client's own
  focus out and back in included, and on Windows while its client read through
  crossterm; through ttyr's reader (plan 18 step 8, focus records read since
  ttyr 861f668) its Windows run is CI's first. The test's fixture reads the
  reports through ttyr's reader on every platform since 2026-11-11 (through
  crossterm before, where unpatched crossterm lost the first one in about half
  of the Linux runs, WSL Ubuntu 2026-10-18). Not tried in WSL since.
- **tmux default binds**: most of tmux's defaults are bound (see above);
  `prefix C-z` (suspend-client) errors on Windows, which has no job control.
  Alerts follow tmux 3.6's, as recorded from a running tmux on 2026-10-10 (WSL
  Ubuntu, a client on a pty): `*-action` and `visual-*` as tmux's, the `alert-*`
  hooks, and flags per session's link (`alerts::raise`, checked for a bell
  against tmux by `corpus/formats.toml`). Not looked at more closely: an
  activity alert in the window in sight rings on every burst of output, as
  tmux's did there.
- **`rgb-colour auto`** (the default) decides from the client's environment
  only, not from terminfo as tmux does (`ColourDepth::resolve`, whose `auto` is
  capr's `ColorMode::Auto`, shared with the other kryptic-sh tools, so its rules
  change there, not here), so `TERM=xterm` gets the 16 as in tmux, even on a
  terminal that takes more, and a truecolour terminal that says so by none of
  the variables read (Apple's Terminal, `KITTY_WINDOW_ID` or `VTE_VERSION`
  alone, a `COLORTERM` lost over SSH or `sudo`) gets the 256. Considered and
  left out to match the shared detection rules coordinated with hjkl:
  `KITTY_WINDOW_ID` and `VTE_VERSION`. The 16 are sent as `90`–`97` for the
  bright ones; there is no 8-colour mode (bold for bright, as tmux uses on a
  terminal with 8). `none` follows tmux 3.8a on `TERM=vt100` (recorded
  2026-12-12, `colourless` in `backend.rs`) for what programs and styles usually
  send, but cannot match it everywhere: tmux compares colours as sent, so only
  SGR 40 leaves a background plain, only SGR 37 keeps a reversed cell reversed
  and only SGR 90–97 are bolded, while tmxr's cells hold SGR 40 and `48;5;0`
  (and `bg=black` and `bg=colour0`) alike as colour 0. So tmxr leaves a `48;5;0`
  background plain where tmux reverses it, keeps a reversed `38;5;7` cell
  reversed where tmux draws it plain, and bolds a `38;5;8`–`38;5;15` foreground
  where tmux does not. An RGB black (`#000000`) is reversed in both.
- **Glyph fallback** (`glyphs`, `AnsiBackend::draw`, capr's `sanitize_symbol`)
  redraws every cell symbol as ASCII of the same width for a client that cannot
  draw Unicode, pane content included, since a pane's program sees tmxr's own
  `TERM` and locale, not the client's. Considered and left: DEC line drawing
  (ACS), which a VT100 draws as real lines but which needs the charset switched
  around each run of cells, where `+`, `-` and `|` need nothing. Not done:
  tmux's `-u` flag per client (force UTF-8 whatever the locale), which would be
  the per-client form of `glyphs unicode`; and only what goes out as cells and
  the window title is converted, so a pane's passthrough (`allow-passthrough`),
  the OSC 8 hyperlink parameters and URI `draw` writes raw (they can be
  non-ASCII) and the client's own messages (a session name in the detach line,
  say) reach an ASCII client as they are. Checked locally on Linux only; the
  Windows and macOS runs of `glyphs_auto_follows_the_client_environment` are
  CI's first.
- **Idle cost** (measured 2026-10-21 on the Arch laptop, an attached session
  doing nothing, context switches a second): tmxr's client 0.2 and server 0.6
  (0.4 since 2026-10-23, below), tmux 3.8's 0.0 and 0.1, from tmxr's 20.2 and
  4.5 before the client waited for input and the server for its next deadline
  (`Server::next_due`, `an_idle_client_and_server_do_not_wake`), and 0.8 for the
  server before `util::refresh_commands` (foreground processes, for automatic
  renames) rode on the status line's redraw (`refresh_deadline`): it had kept
  its own timer, a few milliseconds out of phase, so the two woke the server
  apart. What is left is one status redraw per `status-interval`, 5 as
  tmux-sensible sets it where tmux's own is 15, costing a wakeup on the server's
  main and client-write threads each (measured 2026-10-23, release build, 60 s:
  12 each, the client's main thread 12, every other thread 0). The client-read
  thread woke as often until `conn::wait_readable`: blocked in `read`, Linux
  woke it each time the client took a frame off the socket (a socketpair probe:
  50 wakeups for 50 writes, none with `poll` first); it now waits in `poll` for
  input (`a_clients_reader_sleeps_while_frames_go_out`). The writer thread's
  wakeup is the design: the main thread hands each frame to it through a queue,
  where tmux writes from its one thread. With `status-interval 0` the server
  wakes once a second instead, for `refresh_commands`, which then keeps a
  one-second floor; tmux checks a pane's name when the pane prints.
  `Server::next_due` must name every timed duty `tick` runs; one added to `tick`
  without a deadline there runs only when something else wakes the server.
  Windows' client still polls (crossterm's console reader cannot be woken),
  measured nowhere.
- **`#{pane_current_command}` on Windows** still reads the copy
  `util::refresh_commands` keeps, up to a refresh old, as a lookup there
  snapshots every process; Unix reads it when asked (`vars.rs`). Measured
  2026-10-22 (release build, about 320 processes): a live read cost 9 to 29 ms
  an expansion (`display -p` with 20 of them, 40 calls, against
  `#{pane_index}`), the cached copy nothing measurable, so the copy stays; a
  status line naming each window's command would take a snapshot a window a
  redraw.
- **OSC 8 hyperlinks** (decided by the owner 2026-10-22: kept by the emulator,
  vt1k since 2026-10-24, with `Screen::clear_hyperlinks` for `clear-history -H`,
  a cell's link a `u16`): render puts the number of a link and underline style
  and colour together in the frame cell's `underline_color` (`backend::Links`, a
  table of decorations; nothing else uses that field), so ratatui's diff redraws
  a cell whose link or underline alone changed, and `AnsiBackend::draw` writes
  it as OSC 8 and SGR (`a_programs_hyperlink_reaches_the_client`). The owner
  chose this over an overdraw pass or tmxr's own diff. Still unlike tmux: links
  go to every client, where tmux sends them only to terminals whose
  `terminal-features` have `hyperlinks`. Copy mode's snapshot keeps a cell's
  link the same way, in its style's `underline_color` (`copy::link_of`),
  resolved through the pane's vt1k table when drawn
  (`copy_mode_keeps_a_lines_hyperlink`). A client's and a pane's link tables
  only grow (`u16` of them in a pane, then text is unlinked). Seen drawing
  cleanly in Alacritty 0.17 (2026-10-22, nested Hyprland), and a click on a link
  there, with tmxr's mouse off, gave Alacritty's hint command the link's URL (an
  X11 Alacritty driven by `xdotool`; the hint set to a command that only records
  it).
- **vt1k replaced vt100** (the owner's call, 2026-10-24): each pane's emulator
  is [vt1k](https://github.com/kryptic-sh/vt1k), kryptic-sh's own crate on vte,
  pinned by `rev` in the root `Cargo.toml`. Its API and behaviour follow vt100
  0.18 with the kryptic-sh fork's additions (the fork's branches `scroll-alloc`,
  `visible-row`, `trim-on-scroll`, `line-cells`, `hyperlinks`, `saved-screen`,
  `reflow`, `sgr-colon` and `underline-styles`, now retired), held to it by
  vt1k's `tests/parity.rs`, which feeds random sessions to both and compares
  everything either shows; entries here that say what vt100 does describe vt1k
  too. Where vt100 panicked (a combining character after a widened one on a
  one-column screen, `CSI @` past a row's end) vt1k does not, and viewing its
  history no longer clears the rows' wrap flags. Rows of history are packed, so
  `Screen::line_cells` hands out a `Cow`. Measured on the Arch laptop (release
  builds, 50000 full lines of 80 columns, server RSS): 155 MB with vt100, 21 MB
  with vt1k (tmux 3.8: 38 MB). Under a flood (`seq 1 2000000` into a detached
  120x40 pane, end by `wait-for`, four performance cores) the server took
  0.58–0.68 s against vt100's 0.58–0.72 s, and the parsers alone 340–366 ms
  against 507–538 ms; before vt1k's `Row` kept where its written cells end,
  finding it took 40% of the server's time (pprof). The vt100 fork's
  packed-history branch (`packed-history`, never pushed) is superseded.
- **No frame-rate cap**: the server renders after each pass of its loop, and a
  pass stops handling events after `DRAIN_BUDGET` so a flood still repaints.
  Each pane's output waits in a bounded queue (`output::QUEUE_LIMIT`) that
  blocks the reader when full; before that queue, an unbounded channel let `seq`
  on Linux CI bury a key press under 6–9 s of output (2026-10-09).
  `detach_stays_responsive_under_flood_output` checks every CI platform detaches
  within 5 s under a flood. Frame rate itself is not capped or measured;
  considered and not done (2026-10-14): tmux has no cap either (it redraws once
  per pass of its event loop, as tmxr does), and nothing has shown a need. A cap
  is worth adding only with a measurement showing frames wasted. Measured
  2026-10-22 on the Arch laptop: a 120x40 client in a pty, its pane printing
  `seq 1 2000000` (its end signalled by `wait-for`), was sent 20160 to 132753
  bytes by tmxr (release build, three runs) and 1961163 to 1997129 by tmux 3.8,
  in 0.63–0.73 s against tmux's 0.67–0.85 s: tmxr already sends a fraction of
  what tmux does under a flood, so a cap would save nothing measurable there.
- **Resurrect**: a pane's title is saved and restored, but a restored program
  that titles itself wins, and on Windows ConPTY reports cmd's own title as it
  starts, so there a saved title barely shows. Arguments are restored only for
  programs in `resurrect.restore-args`. Arguments that are not UTF-8 are not
  saved.
- **`prefix y` (`copy-command-line`) without prompt marks relies on the shell's
  line keys**: a shell that sends OSC 133 prompt marks needs no keys, but one
  that does not, in vi mode or bound differently, does not move to the line's
  ends on `C-a` / `C-e` (Home / End on Windows), and the copy is then wrong, as
  with tmux-yank's. That path waits for the pane to settle, but a shell slower
  than `copyline::STEP_LIMIT` to redraw is read early. A mark is dropped once
  the history is full (`Emulator::input_start`), since lines then scroll away
  uncounted. Tested end to end with cmd (Windows; ConPTY passes OSC 133 through)
  and bash (CI), with and without marks. fish 4.9.3 (Arch, 2026-10-26, by hand)
  sends prompt marks of its own, with or without a config (`--no-config`), so it
  takes the marked path: `echo one two three` with the cursor moved back five
  columns was copied whole and the cursor left where it was, where the keys
  would have moved it to the end; its fallback keys were not exercised. Not
  PowerShell or zsh.
- **Windows `kill()` on a pane child** returned "There are no more files" (os
  error 18) in a test; not a bug in practice. `Server::kill_pane` calls `kill()`
  and then drops the pane, closing the ConPTY, and that does end the programs
  (which of the two does it was not isolated): verified by hand on 2026-10-09
  with the real binary, both a pane running `ping -t` directly and `cmd.exe`
  running it (no `PING.EXE` left 2–3 s after `kill-pane`).
- **Windows foreground process** = newest direct child of the pane's process
  that is ≥ 0.5 s old (skips prompt helpers like starship). A program launched
  less than 0.5 s before `C-h` is not yet seen as in front.
- **Passthrough on Windows needs the bundled ConPTY.** Windows' built-in ConPTY
  forwards a program's DCS but drops its `ESC \` terminator (Windows 11 build
  26300), with or without `PSEUDOCONSOLE_PASSTHROUGH_MODE`, which it accepts and
  ignores. Microsoft's newer ConPTY keeps it, so the Windows release ships its
  `conpty.dll` and `OpenConsole.exe` (NuGet `Microsoft.Windows.Console.ConPTY`
  1.25.260930003, pinned by SHA-256 and signature-checked in
  `pkg/windows/fetch-conpty.sh`) and `emulator::passthrough_supported` turns
  passthrough on when both sit beside `tmxr.exe`. Builds from source use the
  built-in ConPTY and keep it off. CI's `test-conpty` job runs the Windows suite
  on the bundled one. Tried with a real image protocol (2026-10-10, Windows
  Terminal 1.24, bundled ConPTY, by screenshot). Passthrough used to be sent
  from wherever the previous frame left the terminal's cursor, stale when text
  came just before the image; it now goes from the pane's cursor
  (`Emulator::take_passthrough` returns it, checked by tests). Whether that
  changed anything visible here is not established: a red sixel drew in the
  right place before the fix, and a single transparent sixel after it was not
  drawn (the frame stayed intact that time). Open: printed three in a row,
  Windows Terminal showed only one, in the last one's colour, at the first one's
  place, over a black area. The client's exact output (captured in a test)
  replayed straight into Windows Terminal drew all three correctly, so the bytes
  and their positions are right; what differs live is that frame redraws arrive
  between the images. Why Windows Terminal then loses them is a guess (text over
  image cells), not checked. tmux 3.6 (WSL Ubuntu, `allow-passthrough on`, two
  panes) in the same Windows Terminal gave the same result, its black area also
  hiding the second pane and the status line, so this is not tmxr-specific. Not
  tried in other terminals.
- **Windows `pane_current_path`** prefers what the shell announces (OSC 7 / OSC
  9;9), then reads the foreground process's directory from its PEB
  (`process::win::current_dir`, x64 offsets; tested with cmd's `cd /d`).
  PowerShell's `Set-Location` does not change its process's directory, so
  PowerShell still needs the README's prompt snippet. A 32-bit (WOW64) program's
  directory is read from its 32-bit PEB (tested with `SysWOW64\cmd.exe`). An
  elevated program's is not verified (expected to fail to open, falling back to
  the start directory).

- **The `leaky` tests had a cause, fixed on 2026-10-09**: a server started by a
  test inherited the test's own output pipe (Windows passes every inheritable
  handle on), so a server still exiting after `kill-server` held it past the
  test's end. The same leak made a script reading `tmxr new -d`'s caller's
  output wait until the server exited (a cmd pipeline took 127 s instead of 1
  s). Servers no longer inherit anything (`spawn::spawn_detached` on Windows,
  `close_inherited_fds` on Unix). If nextest reports "leaky" again, its `LEAK`
  line names the test; it would be a different cause.
- **`session_picker_shows_the_highlighted_session_in_the_client` (then
  `session_picker_previews_the_highlighted_session`) timed out now and then**
  (twice recorded, both in slow full runs). Probable cause, found 2026-10-10: it
  typed `echo preview-marker` into a session made a moment before, the ConPTY
  Enter stall above, so the marker never printed. It now waits for the prompt
  first, as do the other tests that type into a new pane; 10 full runs without
  retries afterwards had no failure, against 2 failures in the 16 runs before.
  If it fails again, the stall is not the whole story.
- **`if_shell_picks_a_command_by_status_or_format` failed once** (2026-10-14, a
  full local Windows run): the
  `if-shell 'exit 0' "run-shell 'echo deep'" ; display -p after` step did not
  give `["deep", "after"]`. Its output was not captured; it passed 5 runs alone
  and 2 full runs right after. If it recurs, keep the `out` the assertion
  prints.
- **`popups_and_menus_are_placed_where_tmux_places_them` failed on macOS**
  (2026-10-18, CI run 39067127625, the `no test writes real user state` job, all
  three tries): after the test sent a lone Escape, the menu stayed open until
  the 30 s timeout. The regular macOS test job passed in the same run, and
  re-running the failed job passed. Again in run 39078626637
  (`test macos-latest`, all three tries; the rerun passed): two of about thirty
  macOS jobs that day, none before it as far as checked, so something from that
  day's changes (the terminal title, focus reports, the notification hooks) may
  make it likelier. Not reproduced or explained.
- **Handoffs to tmxr** at a program's edge: hjkl 0.42.2 (its `App::nav_step`,
  unit-tested in hjkl's suite) and nvim with
  [tmxr-navigator.nvim](https://github.com/kryptic-sh/tmxr-navigator.nvim)
  (tested in its own CI against a tmxr release). tmxr's CI job `handoff` runs
  both against the commit under test on Linux, macOS and Windows:
  `apps/tmxr/tests/handoff/hjkl.sh` and the plugin's `tests/integration.sh`, at
  the releases pinned in the job (`HJKL_VERSION`, `NAVIGATOR_VERSION`). The hjkl
  script fails with hjkl 0.42.1, which has no handoff (checked on Windows,
  2026-10-11).
- **The outer terminal's title** (`set-titles`, `render::title`): on by default,
  where tmux's is off, with a `set-titles-string` that takes the program's
  title, else `#S:#W` (asked for 2026-10-18). "The program set no title" is read
  as `#{pane_title}` equal to `#{host}`, the value tmux and tmxr give a pane
  with none, so a program that titles itself with the bare host name shows as
  unset. Not done: the terminal's own title is not saved and given back on
  detach (`CSI 22;0t` / `CSI 23;0t`), as tmux does not either; a title set while
  a client is attached reaches it with the next frame, as any change.
- **A resize just after attaching went unseen on Linux** (2026-10-18), in
  `refresh_client_sets_and_clears_client_flags` under load (CI run 39064458482):
  the client's log showed the `x` typed after the resize but no `Resize` event.
  The cause was crossterm's dropped SIGWINCH (fixed then in kryptic-sh's
  crossterm fork, since dropped: ttyr reads the client's input and carries the
  fix), reproduced deterministically on 2026-10-20 (Arch Linux): a resize and a
  key arriving while a lock command runs, when the client reads nothing, lost
  the resize every time with the old crossterm and none with the fix
  (`a_resize_and_a_key_arriving_together_both_reach_the_server`, which passes
  with the old crossterm when no key comes). The flags test resizes once again.
  A resize between the client's hello and crossterm's first read was lost too
  until 2026-10-24 (`a_resize_while_the_client_attaches_is_seen`). Not
  established: whether the same fix explains the focus report the e2e key-log
  fixture lost in about one full Linux run in four when it arrived before the
  fixture's first crossterm `read` (none in twelve once the fixture polled
  first, `key_log_fixture`), or the one the "Pane focus" entry describes. A
  standalone probe the same day (a program sleeping in raw mode while `CSI I`
  was written, then reading with crossterm) lost none of 20, with the old
  crossterm, so input that comes before the reader exists is not lost by itself.
- **From a code review by a sub-agent (2026-10-18).** Found by reading code and
  tmux 3.6's source; nothing was run. Items marked _checked_ were confirmed by
  reading the code again; the rest are as reported.
  - A config error at start leaves out only the settings it is in
    (`tmxr_config::load_keeping`, since 2026-10-23), and the first client to
    attach is told which; a file that is not TOML still gives the defaults, as
    it has no settings to keep. `source-file` of a `.toml` keeps a file's good
    settings the same way (`tmxr_config::load_file`), applying only those and
    failing with the rest named.
  - Performance: entering copy mode still copies the whole history
    (`copy::snapshot`), each line as its text and runs of styles (30–38 MB in
    copy mode over 50000 lines of 80 columns, 2026-10-24; it took 5–6 ms for
    50000 lines on 2026-10-21, not timed since); `util::refresh_commands` takes
    one process snapshot each `status-interval` (5 s by default) for every pane
    on Windows (`process::Processes`; it took two a pane before 2026-10-22, and
    one costs about 5 ms with 348 processes, release build);
    `#{pane_current_path}` inspects the process on each expansion: on Windows, a
    release build showed no measurable cost against `#{pane_index}` (40 calls of
    20 expansions each, 2026-10-20; a debug build took about 28 ms an
    expansion). Not cached, as a cache would give
    `split-window -c '#{pane_current_path}'` a directory from before a `cd`.
    (`#{m:…}` and `s/…/` keep their compiled patterns, `format::compiled`: 89 µs
    an expansion with two patterns before, 7 µs after, release build,
    2026-10-20.)
- **tmux 3.6 features tmxr lacks** (the same review; compared against tmux's
  `cmd-*.c`, `options-table.c` and `format.c`, not run):
  - Formats: `#()` jobs run as tmux's (`format_jobs.rs`), and a job no format
    has started for an hour is dropped (`FormatJobs::tidy`, unit tested; the
    server's tick calling it is not observed by any test); a job's run is
    stopped with SIGTERM to its own process, as tmux's job_free, and reaped on a
    thread of its own (one that ignores the signal runs on, as under tmux), and
    in both a command's own children outlive it unless the shell `exec`s them; a
    syntax error ends the expansion as tmux's for a comparison, `m:` or `R:`
    without its comma (`format::expand_item`), and a loop or `N:` whose lookup
    fails gives what tmux's does (compared by
    `loops_and_n_whose_lookups_fail_as_tmux`); many of tmux's format variables
    (compare tmux's `format_table` with `vars.rs` for the list; `cursor_colour`
    and `cursor_very_visible` are kept from OSC 12 / 112 and `CSI 34 l` / `h`
    (`cursor_colour_and_very_visible_as_tmux`), and the client's terminal takes
    the active pane's cursor colour as tmux's Cs / Cr
    (`cursor_style_and_programs_shape_the_clients_cursor`; seen red in Alacritty
    0.17 after a pane's `OSC 12 ; red`, 2026-10-22, nested Hyprland); unlike
    tmux, it is sent to every terminal, where tmux sends it only where terminfo
    or `terminal-features` has `ccolour`, and a leaving client always sends OSC
    112, where tmux does only if it set a colour (as tmxr already did with the
    cursor shape); `cursor-colour` gives the colour where the program sets none
    (`cursor_colour_falls_back_to_the_option`); a program's OSC 10, 11 and 12
    queries are answered as tmux's, ended as each query was
    (`modes::Piece::ColourQuery`, split from the output as vt100 does not say
    how an OSC ended; `Server::colour_answer`), in their place among the pane's
    other answers (`Emulator::take_queries`, `Server::answer_queries`, since
    2026-10-26: they went after all of them, so DA1 asked last came first), from
    `window-style` / `window-active-style` and the cursor's colour
    (`colour_queries_are_answered_from_the_window_style`), and where those leave
    the terminal's own colour, the client terminal's, which the client asks with
    OSC 10 / 11 beside its DECRQM probe at attach (`ClientMsg::TerminalColours`;
    `colour_queries_get_the_client_terminals_colours`; in Alacritty 0.17 on
    2026-10-22 a pane read back Alacritty's own colours, and Neovim (`-u NONE`)
    in tmxr in an Alacritty with a light background set `background=light`,
    where under tmxr 0.9.0 it guessed `dark`; Alacritty answers OSC 10 and 11,
    in the query's terminator, but not OSC 12). The server asks the terminal
    again (`Server::ask_terminal_colours`) when it reports a theme change and,
    at most every `ASK_COLOURS_EVERY`, on a resize, as tmux's
    tty_repeat_requests; the answers come back through the patched crossterm's
    `Event::TerminalColor` (`a_theme_change_asks_the_terminals_colours_again`;
    in foot 1.28 on 2026-10-26, given distinct `colors-dark` / `colors-light`, a
    pane's OSC 11 read the light background after `SIGUSR2` and the dark one
    after `SIGUSR1`). The resize path has no test, as one would wait out
    `ASK_COLOURS_EVERY`. The Windows client is never asked
    (`TerminalInfo::colour_answers` is false: its console hands over key
    records, so an answer would be typed into a pane). A program's OSC 4 palette
    entries (`tmxr_term::palette`) are drawn as it set them and its queries for
    them answered (`palette_entries_a_program_sets_are_answered`,
    `a_programs_palette_colour_is_drawn`); a query for an entry not set is asked
    of the terminal of the client on its window with the latest input and its
    answer passed on, the pane's later answers held behind it until then or
    `requests::TIMEOUT`, as tmux's input_add_request (`crate::requests`;
    `an_unset_palette_entry_is_asked_of_the_clients_terminal`,
    `an_unanswered_palette_request_lets_the_other_answers_go`; in foot 1.28 a
    pane read foot's entry 1 for each theme, ahead of DA1's answer). A client
    that goes drops its requests, as tmux's input_cancel_requests, and the
    answers behind them go at once (`Server::cancel_colour_requests`;
    `a_detached_clients_palette_request_lets_the_other_answers_go` and
    `a_lost_clients_palette_request_lets_the_other_answers_go`, a client
    killed). tmux 3.6's walks the pane's list from the client's first request
    (`entry`, not `centry`), freeing the answers queued after it unsent; not
    copied. tmux's `pane-colours` (a default palette under the program's) is
    missing: adding it needs `tmxr_config::Array` read by index, a config-file
    form for a sparse array, `with_palette` falling back to it, and the emulator
    told it, as it answers OSC 4 queries itself (considered 2026-10-22, not
    started: little used); an empty OSC 104 leaves the OSC 10 / 11 colours, as
    tmux 3.6 shows it (its colour_palette_clear resets them, but nothing marks
    the pane's style changed, so they stay until something else does). A
    program's OSC 10 / 11 colours are its pane's, as tmux's palette `fg` / `bg`,
    with tmux's precedence: in the active pane over `window-style` and under
    `window-active-style`, in another under `window-style`
    (`a_programs_default_colours_are_the_panes`); `cursor_shape` and
    `cursor_blinking` are kept from DECSCUSR and `CSI ? 12`; insert mode and
    autowrap are kept, and drawn, by vt1k
    (`insert_mode_and_no_autowrap_draw_as_tmux`); `origin_flag` from vt1k's
    origin mode); and overline is kept and captured but not drawn, as tmux draws
    it only to a terminal it has identified as having it
    (`tty_feature_overline`), which Alacritty is not. Blink, hidden and
    strikethrough are drawn
    (`struck_blinking_and_hidden_text_reach_the_client`); seen in Alacritty 0.17
    (2026-10-24, nested Hyprland): struck text struck through, hidden text
    blank, and blinking text plain, as Alacritty does not blink text. Underline
    styles and colours are kept (the fork's `underline-styles`; the owner chose
    on 2026-10-23 to grow its cell from 32 to 36 bytes for them, over a
    per-screen table or fewer content bytes) and sent as tmux's `usstyle` would
    to a client whose `TERM` names a terminal with `Smulx` in ncurses 6.5's
    terminfo, or kitty or Ghostty (`Server::client_underline_styles`); tmxr
    reads no terminfo, so a terminal outside that list gets a plain underline.
    Unlike tmux, the colour goes with the styles: those entries lack `Setulc`,
    so tmux 3.6 sends no underline colour to Alacritty or foot unless
    `terminal-features` adds `usstyle`, though both draw it. Seen in Alacritty
    0.17 (2026-10-24, nested Hyprland): single, double, curly, coloured curly,
    dotted and dashed as written. Measured the same day (release builds, 50000
    full lines of 80 columns): the server took 138 MB before and 155 MB after,
    and in copy mode 298 and 345 MB, its snapshot cell (`copy::Cell`) grown from
    40 to 48 bytes by `copy::Underline`.
  - Options: every status row is drawn from its `status-format` item by
    `format_draw` (the first from tmux's default unless set), which takes tmux's
    `align`, `fill`, `default` / `push-default` / `pop-default`, lists (cut
    around their focus with their markers, laid out as tmux's `format_draw_left`
    / `_centre` / `_right` / `_absolute_centre`, compared by the
    `a_status_list_*` cases) and its left, right, window, pane, session and user
    ranges (a click sets the mouse's target as tmux's server_client_check_mouse,
    and `#{mouse_status_range}` names the range, a user range's text cut to
    `format_draw::USER_RANGE_MAX` bytes; compared by `corpus/mouse.toml`);
    clicks reach only the first row's ranges. With `status off` and
    `status-position top`, a message covers the window's first row, as tmux 3.6
    shows it (compared 2026-10-20): tmux's `screen_redraw_set_context` would
    draw the window a row down, but a message asks only for the status line to
    be drawn and freezes the terminal (`status_message_set`, `TTY_FREEZE`), so
    the shift shows only after a full redraw (a resize, `refresh-client`), which
    tmxr does not copy. tmxr does not freeze either: a pane's output is drawn
    while a message shows, where tmux holds it until the message goes (not with
    `display-message -C`); (not tested: `send-keys -M` under a top status line
    or in a panned view, which now measure from the mouse's window cell,
    `MouseTarget::col` / `row`, not its client cell);
    `window-status-activity-style` and `-bell-style` default to `default` where
    tmux's are `reverse`, on purpose (tmux's would change tmxr's theme, which
    shows the alert flags in its window format); colour options (`status-fg` /
    `-bg`, `display-panes-colour`, `clock-mode-colour`, `cursor-colour` and the
    rest, all `Word`) keep any text as typed, where tmux 3.6 (seen 2026-10-20)
    refuses `nocolour` or `colour300` with `bad colour` and shows `#ABCDEF` as
    `#abcdef` (and, seen 2026-10-22, refuses `none` for `cursor-colour` though
    it shows its default as `none`, and shows `orchid` there as `#da70d6`);
    checking them as tmux does was considered and declined for now: tmxr's own
    defaults put formats in colour options
    (`display-panes-colour = "#{@thm_blue}"`), which tmux's check would refuse,
    so it needs those expanded first or the theme moved. `editor` edits a buffer
    from `choose-buffer` (`e`) in a popup, as tmux's `popup_editor`, the popup
    taking the picker's place (tmxr's overlay is one at a time) and the picker
    opened again by its command once the editor is done, so it comes back on its
    first row, where tmux's buffer mode keeps the buffer highlighted; on
    Windows, where tmux has no default, `editor` falls back to `notepad` (a
    choice, not tmux's). `escape-time` holds a lone Escape on the server
    (`Server::escape_time`), where tmux's client reads its terminal with the
    wait; tmxr's client reads through crossterm, which already reads an Escape
    and a key that arrive together as Meta and the key, so only keys arriving
    apart are joined there (tmxr's default is 0, tmux's 10).
  - Commands: `capture-pane -a` reads the normal screen as vt100 keeps it under
    the alternate one (doy/vt100-rust#52), where tmux's is a copy taken when the
    alternate screen came on; the two could differ if the pane is resized while
    the alternate screen shows (vt100 resizes the hidden grid too; not
    compared). `capture-pane -e` writes the attributes as tmux's
    grid*string_cells_code, the overline as `5:3` as tmux does
    (`capture_pane_e_writes_blink_hidden_strikethrough_and_overline_as_tmux`),
    and `38;5;n` for n below 16 as the plain or bright code, as vt1k stores both
    alike. A line's allocation (what `-N`, `-e` and a plain capture run to) is
    worked out from what was written (`allocated` in `cmds/pane.rs`, as
    `grid_expand_line` rounds), where tmux's comes from the line's whole
    history, so a line written long and then cut short differs; an erased cell
    counts as unwritten (known divergence
    `capture_pane_t_counts_an_erased_cell_as_written`). The oracle cannot catch
    a difference on a capture's last line, as it trims the output's end. tmux
    also keeps a tab as the tab character, where `vt100` keeps the spaces it
    moved over; `split-window -I` and `display-message -I` read the client's
    whole input before showing it, where tmux shows it as it arrives (tmxr's
    client sends standard input ahead of the command); an empty pane is restored
    by resurrect empty, without what was shown in it; `display-message -v`;
    `display-message -a` lists tmxr's variables (`vars::NAMES`), fewer than
    tmux's; the `choose-*`pickers' tagging and sort keys (tmux's`t`, `T`, `O`),
    which tmxr's picker has no counterpart for; `choose-tree -F`replaces the
    text after a row's mark, where tmux's is the whole tree
    line;`command-prompt`Tab completes and offers menus as tmux's (names,
    sessions, a session's windows,
    the`target`and`window-target`types;`prompt_tab\*`in`corpus/keys.toml`),
    though which ten names a long menu keeps was matched by result (the last
    ten), not read from tmux's code.
  - Hooks and modes: the client's theme follows its terminal as tmux's: the
    client sends `CSI ? 2031 h` and `CSI ? 996 n` as its terminal starts and
    `CSI ? 2031 l` as it stops, and the terminal's `CSI ? 997 ; 1 / 2 n`
    (through the patched crossterm's `Event::ColorScheme`) sets
    `#{client_theme}` and runs `client-dark-theme` / `client-light-theme`
    (`the_terminals_color_scheme_is_the_clients_theme`; in foot 1.28 on
    2026-10-23 a client read `dark` at attach and followed foot's `SIGUSR2` /
    `SIGUSR1` to `light` and back, each running its hook; Alacritty 0.17 does
    not report, answering DECRQM for 2031 with `0`). A change has the terminal's
    colours asked again (see the colour queries above). A pane's `CSI ? 996 n`
    is answered as tmux's window*pane_get_theme (`Server::pane_theme`;
    `a_panes_color_scheme_query_is_answered`). A pane's mode 2031 is not kept
    and gets no reports: tmux 3.6 sends them only when something marks the
    pane's theme changed (a new pane, a style option, `select-pane`, OSC 10 /
    11, a pane moved), not when a client's theme changes, which is little use;
    not done. Copy mode's `next-prompt` / `previous-prompt` (compared with tmux
    3.6 in `corpus/keys.toml`) read OSC 133 marks the emulator keeps by line
    number (`Emulator::prompt_lines`, rows lost off the history counted by
    vt100's `on_scroll`); a mark stays on its number where a scroll region or a
    line insert or delete moves lines within the screen, where tmux's line flags
    move with the line (shells do neither). Word and line selection moving away
    and back to where `select-word` / `select-line` left the cursor (by
    characters, words and lines) is compared with tmux
    (`\*\_selection_back*\*`in`corpus/keys.toml`); other paths back were not.

- **`server did not start` under a full `cargo test`** (Windows, three times on
  2026-10-20: `lock_hands_the_keys_to_the_lock_command`, then
  `layout_matches_tmux` and `option_scopes_match_tmux` in one run): a client
  gave up waiting for its server's pipe (`wait_for_server` in `tmxr-client`,
  `SPAWN_TIMEOUT`). Each passed alone and in the next full run. Two more
  one-offs under a full run the same day, each passing alone:
  `move_window_renumbers_and_replaces` found its session's windows gone, and
  `alerts_follow_the_action_and_visual_options` attached to a server with
  `no sessions`; a guess is a pane's `cmd.exe` failing to start under the load,
  its session and server going with it. Again on 2026-10-22:
  `remain_on_exit_failed_monitor_bell_and_rename_format` found
  `no server running` at its first check, just after its `new-session -d`, and
  passed alone three times running. Not new: run twice each the same day, the
  e2e suite alone failed one test (a different one each time) in one of two runs
  at `4e59d9a`, from before that day's work, and the same at the day's end, so
  the rate is unchanged; a full `cargo test` fails one about every run. Load
  decides it: with other programs busy, the e2e suite alone failed five or six
  tests in a run, and with the machine idle none (178 of 178, the same day).
  Timing checks fail the same way under load:
  `run_shell_holds_its_command_list_and_reply` (`run-shell -b` returning within
  2 s; 2.65 s and 2.28 s in two full runs), `display_menu_runs_the_item_picked`
  (3.1 s to show) and `display_popup_runs_a_command_over_the_panes`, each
  passing alone three times running. The servers did start, only late: after the
  third, two `__server` processes for the failed run's pipes (`oracle-58296-44`,
  `-45`) were still running 20 minutes on with no session, so the client's wait
  elapsed before the server opened its pipe. Such a server used to run for ever
  with no session; since 2026-10-22 one that has had no session and has no
  client goes after `STARTUP_GRACE` (`Server::check_exit`, with `exit-empty`;
  `a_server_nothing_reaches_goes_after_its_grace`), longer than the client's
  `SPAWN_TIMEOUT`, which a const assertion holds it to. Considered and declined:
  the client killing the server it spawned when it gives up, as a server that
  did open its pipe may by then serve another client. A busy pipe is not the
  cause (read 2026-11-04): interprocess 2.4.7's connect, in its default
  `ConnectWaitMode::Unbounded`, meets `ERROR_PIPE_BUSY` with `WaitNamedPipeW`
  and waits on (`RawPipeStream::connect_spin_loop`), so a busy pipe makes a
  client wait, never fail. Why the start took so long under load is still not
  known, so the failures themselves remain. Two full Windows
  `cargo test --workspace` runs on 2026-11-04 failed none (492 passed in each).
- **`word_separators_and_wrap_search_reach_copy_mode` failed once** (Windows,
  full e2e suite, 2026-10-18) at its first `#{copy_cursor_word}` check; four
  runs alone and the next full run passed. The failure output was not kept, so
  the cause is unknown: a guess is ConPTY redrawing the pane after
  `cmd /c echo`, moving the line `history-top` lands on.
- **Two dependencies held below their latest** (2026-10-26, after
  `cargo upgrade --incompatible allow` and `cargo update`): `psm` and
  `generic-array` stay at what termwiz 0.23 (through ratatui-termwiz, through
  ratatui 0.30) pins exactly; they move when termwiz does.
- **Two one-off failures in a full Linux run** (2026-10-26, Arch, oracle on):
  `tmuxs_pane_menu_works_from_the_prefix_and_the_right_button` (e2e) and
  `keys_match_tmux` (oracle) failed once each in a full
  `cargo test --workspace`; each passed alone (the first three times running)
  and in the next full run. Not looked into. `keys_match_tmux` failed so again
  on 2026-10-29 (its failing case not kept), passing on the rerun.
- **Flags the command table accepts that change nothing** (from an audit of
  every `cmd!` entry against its arm and helpers, 2026-10-18; the ones that did
  matter are implemented or refused since). Harmless, as what happens anyway:
  `customize-mode -N` (tmxr's picker has no preview), `-v` on `split-window` /
  `join-pane` / `move-pane`, `rotate-window -U`, `choose-tree -s`,
  `set-option -s` (tmxr picks the table from the name), and `-Z` on
  `choose-buffer`, `choose-client`, `choose-tree`, `find-window` and
  `customize-mode` (tmux zooms the pane under its pane modes; tmxr's pickers are
  full-screen overlays).
- **What `list-keys` prints of a bind**: its commands re-parsed and its `{ … }`
  blocks in braces, as tmux's (`blocks_print_in_braces_as_tmux`; a
  `tmxr_command::Line` carries which words were blocks to `bind-key`). A bind
  made by a command has its `$VAR` expanded when it is made, as tmux's (compared
  by `a_binds_variables_print_expanded_as_tmux`); one from tmxr's TOML config
  keeps it, to expand when it runs, and prints it as `${VAR}`. tmxr's own
  default binds and their notes also differ from tmux's, so only binds made in a
  test compare.
- **The full e2e suite kills its `wsl.exe` session** (2026-10-18): run as
  `wsl.exe -e bash -lc 'cargo test -p tmxr-cli --test e2e …'`, output stops and
  nothing after the run prints, though a log file shows every test finished.
  Twice the WSL VM restarted with it (`uptime` minutes old, `/tmp` emptied).
  Single tests and the oracle run fine. Not investigated; a guess is a test
  signalling a process group the session belongs to (`detach-client -P` sends
  SIGHUP to client parents). Workaround: log to a file in `$HOME` and read it
  from a new session.
- **Copy mode against tmux 3.6, command by command** (2026-10-23): each
  copy-mode command was run from one start in tmux 3.6 and tmxr, and the cursor,
  view, selection and search formats compared (a scratch script, not kept; the
  fixes have oracle cases in `corpus/keys.toml`). Still differing:
  - Searches, word moves, word selection and bracket matching follow `mode-keys`
    as tmux's (compared from many starts, both modes, `wrap-search` on and off;
    a vi search down from a marked match by
    `a_vi_search_down_starts_after_the_marked_match_as_tmux`). Where the cursor
    is on no mark while marks show, tmux's search down starts at the cursor
    itself; a text search's marks never leave such a cell starting a match, so
    no case compares it.
  - A search's match can run past a wrapped line's end, as tmux's
    (`Needle::row_matches`, compared by
    `a_search_matches_across_a_wrapped_line_as_tmux`): each line's matches are
    those starting on it, read on through the lines it wraps into, for a text
    needle as far as it is long and for a regular expression up to
    `SEARCH_MAX_LINE` columns, as tmux's `WINDOW_COPY_SEARCH_MAX_LINE`. Lines of
    one wrapped line are taken to share a width, as a copy mode's lines do.

- **`C-r` in an incremental search does nothing in tmux 3.6**, and tmxr does the
  same on purpose (seen 2026-10-20): `command-prompt -i` passes the text after
  `C-r` as `-text`, which tmux parses as flags of `search-backward-incremental`
  (its table takes none), so the command is dropped without a word; it works
  only when the template puts `--` first, as tmux's own default bind does not.
  tmxr's `copy::refuses_args` drops the same commands. tmxr's default `C-r` /
  `C-s` binds also lack tmux's `-I "#{pane_search_string}"`, as tmxr has no
  `pane_search_string`.
- **Session groups follow tmux by comparison, not by call** (`groups.rs`): tmux
  calls `session_group_synchronize_from` wherever a command changes a session's
  windows; tmxr keeps each group's window list as last synchronised and, after
  every command and in `Server::settle`, copies the list of whichever member no
  longer matches it to the others. Two members changed between passes would lose
  one's change; no command changes two, as `swap-window`, `move-window` and
  `link-window` between members are refused as tmux refuses them
  (`Server::grouped_together`). A member whose current window went takes its
  last, else a lower, else a higher one: tmux's `session_last` /
  `session_previous` / `session_next` on the old list, not compared beyond the
  oracle's case. Not done: resurrect saves the members' windows as linked
  windows, not as a group, so a restore has no group.
- **`#{pane_dead_signal}` is a number**, as tmux 3.6 shows it on Linux (seen
  2026-10-20: `15` for SIGTERM, from tmux's compat `sig2name`). Where the system
  has `sys_signame` (macOS, the BSDs) tmux may show a name instead; not checked.
  tmxr reads the signal itself on Unix (`wait_exit` in `tmxr-term/src/pty.rs`,
  `waitpid`), which no dynamic-analysis tool covers: CI runs none, and Miri
  cannot run the call.
- **The e2e harness sets `assume-paste-time = 0`**, as its tests type whole key
  sequences in one write; the tests that time pastes set it themselves.
- **A dead pane's line waits for quiet output, not unread bytes**: tmux writes
  `remain-on-exit-format` once the pane's terminal has no unread bytes
  (`window_pane_destroy_ready`, `FIONREAD`); tmxr's exit and output come from
  different threads, so it writes the line once output has been quiet for
  `DEAD_LINE_QUIET` or ended (`PtyEvent::Eof`). Not tested: that a pane reads
  nothing after the line, as tmux closes its terminal there; on Linux the
  shell's exit hangs the terminal up, so no output came after it in any attempt.
- **A width change reflows the screen** as tmux's `screen_reflow`, through the
  vt100 fork's `Screen::set_reflow` (branch `reflow`, carried on `tmxr-0.18`;
  not offered upstream yet, as it builds on #47–#52): each line's rows joined
  and split at the new width (history included, blank rows below counted, as
  tmux's grid keeps them), the cursor kept in its line or moved to its end, the
  normal screen left as it was under the alternate screen until that goes, and a
  wide character counted three columns where a row breaks, as tmux's
  `grid_reflow` counts its padding cell (all compared with tmux 3.6:
  `a_width_change_rewraps_lines_as_tmux` and the three after it in
  `corpus/layout.toml`). Copy mode rewraps its own copy the same way
  (`copy::model::reflow`, as tmux's `window_copy_resize`;
  `copy_mode_rewraps_on_a_width_change_as_tmux`), a second implementation of the
  same rules on copy mode's cells, kept beside the fork's. Prompt marks follow
  their lines (`Emulator::follow_reflow`); the input mark is dropped, so
  `prefix y` falls back to the shell's line keys until the next prompt. Seen in
  Alacritty 0.17 under Hyprland's retiling (2026-10-23).
- **Alternate screen switches** are vt1k's, as tmux's screen_alternate_on /
  \_off (matching tmux 3.6 in the oracle for 47, 1047 and 1049, on and off;
  1049's cursor and pen kept apart from `ESC 7`'s,
  `the_cursor_1049_saves_is_apart_from_esc_7s`).
- **Pane status lines skip tmux's finer border rules**: with
  `pane-border-status`, tmux's `screen_redraw_pane_border` and `check_cell`
  treat the status text's cells as inside the pane and change which pane owns
  the border cells around them; tmxr draws the borders as without status lines
  and writes the text over them, which matched tmux 3.6 in the oracle's two- and
  stacked-pane cases. Not compared: mouse clicks on a status line, and windows
  larger than the client (the text is drawn in window cells).
- **Time expansion is not carried into everything tmux carries it into**:
  `format::expand_time` fills in strftime sequences at each level of a format
  (nested parts, `E:` values, modifier arguments) as tmux's `FORMAT_EXPAND_TIME`
  does, and the status line, the terminal title and `display-message` use it.
  Read against tmux 3.6 (2026-10-20), not run: `pane-border-format` takes it, as
  `screen_redraw`'s `format_expand_time`; menus' items and the `-T` titles of
  menus and popups do not, as tmux's `format_single`. A `#()` job's command and
  output expand without it, and the whole format's strftime pass comes first (so
  a `%` in a command wants `%%`), as tmux's `format_expand1` and
  `format_job_get` (read, not run). strftime covers the C locale's common
  conversions (`format::strftime`); `%Z` is kept as written: `LocalTime` has no
  zone name, and Windows' is a long display name (`Taipei Standard Time`) where
  glibc gives `CST`.
- **tmux's `link-window` and `move-window` drop the mark** of a pane in the
  window they place (2026-10-18, tmux 3.6): `server_link_window` moves
  `marked_pane.wl` to the new link but keeps `marked_pane.s`, so the mark no
  longer validates. tmxr keeps the mark; not copied, as it reads as a tmux bug.
- **`session_bell_flag`, `session_activity_flag`, `session_silence_flag` differ
  from tmux 3.6 on purpose** (decided by the owner, 2026-10-22): tmux's loop
  over the session's windows returns on its first pass, so its bell flag is the
  first window's and the other two test the format's target window (read in
  `format.c`, not run); tmxr's are set when any window has the alert
  (`session_alert_flags_look_at_every_window`).
- **tmux crashes on a session loop's current format from a detached client**
  (2026-10-18, tmux 3.6): `display -p '#{S:a,b}'` run from the command line
  takes down the server, as `format_loop_sessions` reads the client's session,
  which a command client has none of. tmxr marks no session current there. The
  oracle case for the loops therefore leaves that form out; the e2e test
  `client_variables_tell_its_times_and_last_session` covers it with an attached
  client.
- **Oracle checks must be free of side effects**: `compare` in
  `tmxr-compat-oracle` reads a check again until both sides agree, so a check
  that creates something (`new-window -P`) runs twice on a mismatch and fails
  with a misleading error from the other side. Commands that print what they
  made are tested in e2e instead, with the expected strings confirmed against
  tmux 3.6 by hand.

## To check by hand on Windows

Plan 18 step 8 (2026-11-10) moved the Windows client onto ttyr's reader and
guard. It was compiled for Windows here (`x86_64-pc-windows-gnu`) and is tested
only by CI's windows-latest runner; nothing below has run on a real Windows
machine. For each, the code path that decides it is named.

- **Windows Terminal, keys** (`WT_SESSION` set; `Guard::enter`'s `raw_mode`
  turns on `Mode::VirtualTerminalInput` and `Mode::Win32Input`): typing; C-j,
  C-h, Ctrl+Enter and Ctrl+Backspace each firing its own bind; Ctrl+4 to Ctrl+7
  firing `C-4` to `C-7` binds, not `C-\` to `C-_`; AltGr characters on a German
  layout (`@`, `{`, `€`) and a Polish one (`ł`) typed without Ctrl or Alt; Alt
  with a letter; the keypad's digits and Enter apart from the main ones (bind
  `KP1`); Shift+Tab; F1 to F12. Then check what ConPTY actually sends with
  win32-input-mode asked for by the client: if keys come as plain VT instead (no
  releases, Ctrl+Enter as `\n`), conhost ignored `CSI ? 9001 h`.
- **Windows Terminal, the probe** (`Keys::probe`): attaching takes no visible
  second (a probe that times out waits `PROBE_WAIT`), and no stray text such as
  `[?61;…c` or `1;0;27;1;…_` lands in the pane: the answers must arrive as VT
  bytes, not as key records. Then `#{client_theme}` follows Windows Terminal's
  theme as it changes (mode 2031), and a program's OSC 11 query in a pane gets
  the terminal's background.
- **Windows Terminal and the kitty protocol**: Windows Terminal 1.25 speaks it
  itself (its release notes, microsoft/terminal#19817); whether it answers the
  client's `CSI ? u` through ConPTY is not known. If it does, the client is
  kitty tier there: `list-keys` prints no `# needs kitty keys` marks for that
  client (bind `C-S-h` first), and Ctrl+Shift+h fires a `C-S-h` bind.
- **Releases from console key records** (`Server::release_comes`): a program in
  a pane that pushes kitty flags 1 and 2 and logs its input (the e2e
  `key_log_fixture` with `TMXR_E2E_KEY_LOG_RAW=\e[>3u`) gets each key's release
  when the key is let go, not right after the press; holding a key gives repeats
  then one release. This also shows whether a kitty sequence reaches a Windows
  pane through ConPTY at all (plan 18 expected panes to stay at flag 1 or
  below).
- **Mouse** (`Guard::set_mouse` on Windows: `ttyr`'s `Mode::Mouse`, mode 1003
  and SGR alone, where Unix writes 1000, 1002 and 1003): click, drag,
  double-click and the wheel, under Windows Terminal and in conhost; Quick
  Edit's selection off while the mouse is captured and back after
  `set mouse off` and after detaching.
- **Paste**: under Windows Terminal a paste arrives as one paste (bracketed, a
  multi-line paste into a shell not run line by line); in conhost as keys, as
  before.
- **Resize** while attached, and while `lock-client`'s command runs (`hand_over`
  in `tmxr-client`'s `lib.rs` compares the size after), in both.
- **Lock and detach give the console back**: the lock command
  (`set -g lock-command "cmd /c pause"`) reads keys in a normal console (line
  input and echo for `set /p`), the client then takes keys again at once; after
  a detach the shell's console is as before: no win32-input-mode sequences typed
  at the prompt, Quick Edit as it was, line editing back.
- **conhost** (no Windows Terminal): Alt+letter, AltGr characters, the keypad,
  and Ctrl+Enter, which is read as `C-j` (as a terminal's `\n`) outside Windows
  Terminal; no probe is sent (nothing written but the screen).
- **C-Space, C-^ and C-\_ outside Windows Terminal** (`ConsoleBytes` in
  `tmxr-client`'s `terminal/keys.rs`), in conhost (Ctrl+Space, Ctrl+Shift+2,
  Ctrl+Shift+6, Ctrl+Shift+-) and behind ConPTY (a terminal's NUL, 0x1e and 0x1f
  bytes): each fires its `C-Space`, `C-^` or `C-_` bind and reaches a pane as
  that byte. Releases too: a program under kitty flag 2 gets each one's release
  once, also when Ctrl is let go before the key with Shift still held, and a
  plain 2 or 6 typed after it is not read as a release of C-Space or C-^.
- **ConPTY behind another terminal** (Alacritty, VS Code): C-j and C-h binds
  fire; AltGr characters that terminal sends as bytes type themselves (ConPTY
  builds their records from the layout, and ttyr's AltGr rule wants right Alt
  with left Ctrl exactly); 0x1c (Ctrl+`\` there) fires a `C-\` bind.
- **Nested and remote**: a client inside a tmxr pane under Windows Terminal
  reads records (`TMXR` set); one run over SSH from Windows Terminal sees
  `WT_SESSION` only if the SSH server passes it on.
- **Alt+numpad characters**: an Alt code typed by hand (Alt+0228 on the keypad
  types `ä`), and those conhost and ConPTY make themselves for characters the
  layout lacks (`€` or `│` pasted into conhost, or sent as bytes by a terminal
  behind ConPTY): each types its character once, and a program under kitty flag
  2 gets its press and then its release, not a key left held (ttyr 861f668's
  `ConsoleKeys::events`).
- **Focus** outside Windows Terminal (conhost, ConPTY behind another terminal):
  with `focus-events on` and a program that asked (mode 1004), switching away
  from the window and back sends it `CSI O` and `CSI I`, and the client-focus
  hooks run (ttyr 861f668 reads the console's focus records with VT input off).
  Under Windows Terminal the terminal's own `?1004h` reports, with the console's
  records dropped: check each comes once, not twice.

## Not yet verified

- **macOS: the oracle's `split_h_gives_the_new_pane_the_smaller_half` failed
  once on tmxr's side** (2026-11-29, the leak-guard job of a throwaway PR's run
  46168428474, whose change could not reach it): `list-panes` gave `0+100` where
  `0+50` and `51+49` were expected, as if the split had not happened yet when it
  was listed. It passed in PR #19's run (46165854558), in both leak-guard and
  the oracle job. Not reproduced; a check that lists panes right after
  `split-window` may be racing the server.

- **Console windows across the org's test suites** (2026-10-14): every Rust
  repo's `cargo test --workspace` was run on Windows from a shell with a
  console, with a watcher logging each new console or Windows Terminal window
  (polled every 100 ms, so a window shorter than that could be missed). Only
  tmxr's opened any (the server's `run-shell` children, fixed by
  `tmxr_term::child`); gpur, hjkl, hodl, inbx, infr, krypt, langr, lyr, pikr,
  sqeel and hrdr opened none, hrdr's `Start-Process -WindowStyle Hidden` tests
  included. Not checked, as their tests did not run here: buffr (its CEF build
  script failed), crcbl (the linker ran out of memory, LNK1102), tikr (its tests
  do not find `tikr_paper` / `tikr_backtest`) and wayr (Wayland only). sqeel's
  `sqeel-config` has two tests failing on Windows
  (`connection_filesystem_roundtrip`,
  `inline_password_roundtrip_percent_decodes`); not looked into. A process run
  without a console (a GUI, a scheduled task) would give their plain spawns
  windows; crcbl's `crcbl_spawn::command` and tmxr's `tmxr_term::child::command`
  are the pattern for that.

- **The mouse fixes by hand on Windows** (2026-11-04): the drag position
  (61051f2), any-motion 1003 (d934b40), the sideways wheel, no third press on a
  double click and the column-223 clamp (4501364), and `mouse off` giving the
  mouse to a program that asks (c3b5ff3) were never tried in a real Windows
  Terminal. A test server was set up with a logger pane, but no client attached
  before the session ended, so nothing was logged. Only the e2e and oracle cases
  cover them on Windows. To finish it, run a byte logger in a pane (SGR
  1000/1002/1003/1006, and X10 1000/1002), then click, double click, drag, wheel
  up, down and sideways, and click past column 223 in a terminal wider than
  that. Also drag-select in Claude Code inside the pane and with `mouse off`,
  and check the terminal's own selection.

- **`socket-acl` flakes**: a traced repeat on macOS (run 38062106864) was a
  `kill-server` that printed "server closed the connection": the server exited
  before its reply was written, and right after a `kill-server` a new client
  could still reach the dying server. Both fixed (`conn::flush`,
  `Server::begin_exit`); a probe of 300 start/kill rounds lost 3 replies across
  ubuntu and macOS before, none after. The first ubuntu failure
  (run 38057623410) printed the same message but also stalled about 34 s first,
  which this does not explain; untraced, as it predates `set -x`.
- The `.deb` and `.rpm` are installed and run in clean Debian and Fedora
  containers by CI's `install-packages` job on every push to `main`, x86_64 and
  aarch64 (on an Arm runner). The `.apk` of 0.9.0 was installed and run by hand
  in a clean Alpine 3.23.3 container (podman, 2026-10-22): its checksum matched
  the release's, it installed, and a detached session's output, `display -p` and
  `kill-server` worked. The macOS release binaries were not run outside CI's
  smoke step.
