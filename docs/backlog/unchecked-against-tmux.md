# tmux behaviour not compared yet

2026-11-02

Each is a check somebody should still make; an oracle case where one can.

- OSC 52 and titles; mouse events in zoomed or panned windows, and clicks on a
  copy-mode pane whose program asked for the mouse.
- A destination of `-N` with no session (`target.rs` `destination`).
- Clicks on a pane status line, and pane status lines in windows larger than the
  client.
- `#{pane_dead_signal}` on macOS, where tmux may show a name, not a number.
- Which member a session group's window moves to when its current one goes.
- `#[none]` resets colours; `fg=1` sets nothing and `fg=Red` becomes RGB, not
  palette red (no command shows a style as drawn).
- `capture-pane -a` after a resize under the alternate screen.
- Time expansion in `pane-border-format`, menus and `#()` jobs.
- A copy-mode search down from a cursor on no mark.
- Origin mode across a screen switch.
