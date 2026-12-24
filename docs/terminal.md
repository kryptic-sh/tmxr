# Panes and terminal emulation

`tmxr-term` runs one pane's terminal: the PTY (`portable-pty`: a pty on Unix,
ConPTY on Windows), a [vt1k](https://github.com/kryptic-sh/vt1k) parser with
tmxr's OSC and CSI hooks, key and mouse encoding, and process inspection.

## Emulator

vt1k is kryptic-sh's own crate and replaced vt100 (the owner's decision,
2026-10-24). It keeps history packed and follows tmux where the two differ: tab
stops, the scroll region, alternate screen switches and width reflow are
compared with tmux by the oracle. What still differs is
[open](backlog/terminal-differences.md).

Split off in front of vt1k:

- a full reset (`ESC c`), the colour OSCs (4, 104, and 10 / 11 / 12 with `?`)
  and OSC 52, in `modes::ModeSplitter`: the palette is tmxr's, a query's answer
  ends as the query did, vte keeps only 16 of an OSC's parameters, and a copy
  can be longer than the OSC vte keeps (one past `MAX_CLIPBOARD_OSC` is dropped
  whole);
- DCS strings, in `dcs::DcsSplitter`: a `tmux;` passthrough
  (`allow-passthrough`) goes to the clients showing the pane, from the pane's
  cursor; DECRQSS is answered; other DCS strings are dropped.

A program's colour queries are answered from the pane's styles and, where those
leave the terminal's own colour, from the client's terminal. A palette query for
an entry no program set is asked of that terminal, and the pane's later answers
wait behind it, as tmux's `input_add_request`.

Every other OSC is vt1k's, whose `vte` keeps only the first bytes of one
(`MAX_OSC_RAW`): a longer title is cut, and a longer OSC 8 address becomes a
wrong link. The limit is on vt1k's own list.

## Programs

- A pane given no command runs a login shell, as tmux's does, so the machine's
  login profile runs in it (on macOS `path_helper` reorders `PATH`).
- A pane's environment is the server's global one overlaid with the session's,
  plus `TERM` (`default-terminal`), `COLORTERM`, `TMXR` and `TMXR_PANE`.
- A pane is focused while it is the active pane of a window a focused client
  shows; a program that asked (mode 1004) is told. tmxr's pickers do not take
  focus from it.
- A synchronized-output hold ends at its `CSI ? 2026 l`, a reset, a resize, a
  screen switch or `SYNC_TIMEOUT`.
- A dead pane's `remain-on-exit-format` line is written once its output has been
  quiet for `DEAD_LINE_QUIET` or ended, exit and output coming from different
  threads.

## Process inspection

`#{pane_current_command}`, the navigator and resurrect need the foreground
program:

- Unix asks the terminal for its process group and reads that process. On
  Windows it is the newest direct child of the pane's process that has lasted
  `SETTLE_100NS`, which skips prompt helpers; a child created before its parent
  is skipped, as Windows reuses process ids.
- `#{pane_current_path}` prefers what the shell announces (OSC 7, or OSC 9;9),
  then the process's directory. On Windows that is read from the process's PEB,
  32-bit programs' from their 32-bit one. PowerShell's `Set-Location` does not
  change its process's directory, so it needs the README's prompt snippet.
- On Windows `#{pane_current_command}` is the cached copy
  `util::refresh_commands` keeps: a live lookup snapshots every process. A
  status line naming each window's command would take a snapshot per window per
  redraw.

## Resizing

A width change reflows the screen and history as tmux's `screen_reflow`; copy
mode rewraps its own copy by the same rules. Prompt marks (OSC 133) follow their
lines.

## Hyperlinks and underlines

OSC 8 links and underline styles and colours are kept per cell. Links reach
every client. Styles and colours go to terminals whose `TERM` tmxr knows to draw
them (`Server::client_underline_styles`); tmxr reads no terminfo, so others get
a plain underline. A pane's link numbers are a `u16`; past it, text is unlinked
(vt1k's unreleased 0.3.0 reuses them).
