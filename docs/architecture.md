# Architecture

tmxr is a terminal multiplexer in the shape of tmux: a long-lived server owns
every session, window, pane and child process, and thin clients attach to it.
Its baseline is tmux itself plus the owner's
[tmux config](https://github.com/mxaddict/dotfiles/blob/main/.config/tmux/tmux.conf)
and its plugins, built in as tmxr's defaults
(`crates/tmxr-config/defaults.toml`): a fresh install with no config file
behaves like that setup, and there is no plugin system. Linux, macOS and Windows
are all first-class ([platforms](platforms.md)).

tmxr speaks tmux's command language, not its protocol: it cannot talk to a tmux
server, and tmux cannot talk to it. Where behaviour differs on purpose, see
[differences from tmux](tmux-differences.md).

## Processes

- **Server** (`tmxr __server`): one per socket label (`-L`) or path (`-S`). A
  `new-session`, `start-server` or `resurrect-restore` that finds none starts
  it, detached from the terminal.
- **Attached client**: puts the terminal in raw mode, sends input events and
  size changes, and writes the bytes the server sends straight to stdout.
- **Command client** (`tmxr <command>`): sends one command list, prints the
  reply and exits with its status.
- **Pane holders** (`tmxr __holder`), only with `pane-holders` on:
  [pane holders](pane-holders.md).

The server composes each client's frame, as tmux does, so the client stays
trivial and every platform looks the same.

## Server

Plain OS threads and one `std::sync::mpsc` channel; no async runtime. A single
state thread owns the model (`Server`). Every other thread (pane readers and
waiters, the accept thread, client readers, shell commands) sends it an `Event`,
so every change is sequential without locks.

- Rendering is dirty-driven: the state thread drains every queued event, then
  renders each client whose view changed. There is no frame interval.
- An idle server sleeps until the soonest timed duty (`Server::next_due`). A
  duty added to `tick` needs a deadline there, or it runs only when something
  else wakes the server.
- Each client's outbound queue is bounded (`CLIENT_QUEUE`). A full one drops the
  frame and the next is a full redraw, since frames are diffs against what the
  client last received.
- A pane's output waits in a bounded `OutputQueue` (`QUEUE_LIMIT`), which holds
  the program back rather than growing without limit.

## Client

A thread reads the terminal with `ttyr` and sends `ClientMsg::Input`; the main
thread reads the server's messages. Keys are decoded once, in the client: the
server never parses terminal input bytes. A guard and a panic hook both restore
the terminal. The client that gives up waiting for a server it started
(`SPAWN_TIMEOUT`) does not kill it, as it may be about to serve others.

## Model

Sessions hold windows by index, windows hold a tree of panes
(`hjkl_layout::LayoutTree`), and clients, paste buffers and options hang off the
server. Ids (`$`, `@`, `%`) are never reused, so targets in scripts stay stable.

- `base-index` and `pane-base-index` are 0, the values the owner's tmux config
  sets.
- Targets are tmux's (`tmxr-server`'s `target`), except for
  [dotted session names](tmux-differences.md#kept-on-purpose).
- A window linked into several sessions is one window.
- `window-size` is `latest`, `largest`, `smallest` or `manual`
  (`resize-window`).
- With `synchronize-panes`, input typed in a pane also goes to the window's
  other synchronized panes, each encoded for that pane's own modes.

## Naming

- The binary and repository are `tmxr`; crates are `tmxr-*` under `crates/`, the
  binary under `apps/tmxr` (crate `tmxr-cli`, as `tmxr` is taken on crates.io).
- Command, option, key and format names are tmux's.
- A pane's environment holds `TMXR`
  (`<socket>,<server pid>:<instance>,<session id>`) and `TMXR_PANE`
  (`%<pane id>`), mirroring `TMUX` and `TMUX_PANE`. `TMUX` is not set: it would
  point tmux at a socket it cannot speak.
- Config, data and state live under `tmxr` in the directories `hjkl-xdg`
  resolves (`~/.config/tmxr`, `~/.local/share/tmxr`, `~/.local/state/tmxr`), on
  every platform. Server logs are in `logs/` under the state directory, never on
  the terminal.
