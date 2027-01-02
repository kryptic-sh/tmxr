# Rendering, status line, pickers and copy mode

## Frames

For each client the server draws a ratatui frame (panes, borders, status line,
overlays) into its own backend (`AnsiBackend`), so each `Output` holds only the
cells that changed. OSC 52, the bell, the terminal title and mode switches
follow the diff.

A client whose terminal knows mode 2026 gets each frame between `CSI ? 2026 h` /
`l`; it is asked at attach, not configured, where tmux reads terminfo or
`terminal-features` (the owner, 2026-10-21). What is typed while it reads is
passed on.

There is no frame-rate cap (considered and not done, 2026-10-14): tmux has none,
and under `seq 1 2000000` in a 120x40 pane tmxr sent its client a small fraction
of what tmux 3.8 did (measured 2026-10-22).

An idle server and client wake only for the status line's `status-interval`
redraw (`Server::next_due`).

## Theme and colours

The palette is Tokyo Night, the desktop's, laid out as the owner's catppuccin
status line: `@thm_*` user options named after catppuccin's roles in
`defaults.toml`, which the styles reference. Another palette is a config file
overriding them.

`rgb-colour = "auto"` and `glyphs = "auto"` decide per client from its
environment only, not terminfo, by capr's rules, shared with the other
kryptic-sh tools: change them there. `KITTY_WINDOW_ID` and `VTE_VERSION` are not
read, to match them. DEC line drawing was left out of the fallback: it needs the
charset switched around each run of cells. A client without Unicode gets every
cell as ASCII of the same width; passthrough, hyperlink URIs and messages go as
they are.

## Status line

Each row is drawn from its `status-format` item by `format_draw`, with tmux's
alignment, lists and ranges. tmxr does not use `hjkl-statusline`, an editor's
status line without per-segment styles.

The client's terminal title is set by default (`set-titles`, where tmux's is
off) and is not restored on detach, as tmux's is not.

## Pickers

The session, window, buffer and client pickers replace tmux's `choose-*` modes,
over `hjkl-picker`. They open in a normal mode (`j`/`k`, `q`), and `i`, `a` or
`/` start typing a fuzzy filter. The session picker lists the current session
first, the rest most recently used first, and opens on the second, so `Enter`
goes back to the last one.

- While it is open the client shows the highlighted session in place of its own,
  without switching to it. When no attached client holds (or, with
  `aggressive-resize`, shows) a highlighted session's window and `window-size`
  is not `manual`, the window sizes to the viewing client so the preview fits
  its viewport; a session with an attached client keeps that client's size. The
  window picker previews the highlighted window's active pane under its list.
- A `+` marks a session that printed since a client last saw it, worked out when
  the picker opens.
- A click picks a row or `[X]`; the wheel and the preview take no mouse.

## Copy mode

Entering copy mode snapshots the pane's history and screen, so the program keeps
running and the view is frozen, as tmux's. tmxr implements tmux's `-X` commands
itself (`copy/`); driving `hjkl_engine` was set aside, as that is an editor that
wants a host and a surface a frozen grid lacks.

A cell keeps its OSC 8 link as the number its screen gave it, so the links the
lines name are copied with them (`copy/links.rs`): under `copy-mode -s` and in
view mode that screen is not the pane's. `clear-history -H` empties the links
copied from its pane; the modes stay open over their text. tmux's copy shares
the pane's table, so a `copy-mode -s` copy elsewhere loses its links there too,
while the pane's own copy mode it leaves before clearing, with or without `-H`.
A terminal reset (`ESC c`, `send-keys -R`) leaves the copied links, as tmux's
leaves its table.

A copy goes to the paste buffers, as OSC 52 to the clients, and to the local
clipboard of the desktop the copying client sits at (`clipboard::Local`), unless
`set-clipboard` is `off`. On Linux and the BSDs a selection lives only while its
process does, so each copy runs `tmxr __clipboard`, which holds it until the
next copy or the server's exit; with no client attached nothing reaches a local
clipboard. After a compositor restart the old helper stays, idle, until the next
copy.
