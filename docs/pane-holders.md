# Pane holders

With the server option `pane-holders` on (off by default), each pane's terminal
and program live in a small process, `tmxr __holder`, that outlives the server,
so a server can be upgraded or can crash without ending the programs. Chosen
over the server re-executing itself, handing its descriptors to a new one, and a
resurrect restart, as the one that works the same on Unix and Windows. Making it
the default waits on [measurement](plan/pane-holders-default.md).

The holder is `apps/tmxr/src/holder.rs`, its protocol `tmxr-proto`'s
`holder.rs`, the server's side `tmxr-server`'s `pane_io.rs`, and the state file
`state_file.rs`.

## Decisions

- **One holder per pane**, so a fault costs one pane and a server restart
  touches nothing shared. Popups stay in the server.
- **The emulator stays in the server.** It changes often; a holder that parsed
  output would have to change with it. A holder carries bytes, keeps the last of
  them in a numbered ring (`DEFAULT_RING_CAPACITY`), and reports the program's
  exit.
- What to run reaches a holder in a message, never on its command line, which
  other users can read.
- `pipe-pane`'s child runs in the holder, so a pipe survives an upgrade with no
  gap.
- `respawn-pane` reuses the holder.
- An orphaned holder keeps its program until a server adopts it, unless
  `pane-holder-timeout` is set.

## State across a restart

- **An upgrade** saves each pane's emulator as a snapshot (`tmxr-term`'s
  `emulator/snapshot.rs`, `SNAPSHOT_VERSION`) in a file of the server's state
  directory, and the new server resumes the ring from the last byte the old one
  read. A pane whose parser is mid-sequence then, or whose effects wait to be
  taken, gets no snapshot (`Emulator::snapshot` refuses it) and is replayed, as
  after a crash ([open](backlog/upgrade-mid-sequence-replay.md)). The state is
  not sent through the holders: a large history exceeds a frame.
- **Always**, the server tells each holder the pane's input modes when they
  change. After a crash they keep, say, bracketed paste on, so a multi-line
  paste does not run as commands.
- **A crash** has no snapshot: the new server replays the ring into a fresh
  emulator and applies the modes. Output older than the ring is lost. That is
  accepted: crashes are rare, and periodic snapshots would cost writes and CPU
  in proportion to history.
- **Replayed output has no effects**: it answers no query and repeats no
  clipboard write, passthrough, rename, bell or pipe write. A query asked while
  no server was connected gets no answer, and a ring that starts inside a
  sequence shows garbage until the next one.
- **Not carried** over a restart: copy mode, popups (their programs end with the
  old server), menus and other server-only state, which start afresh as after an
  attach.

The model (sessions, windows, layouts, options, hooks, binds, buffers, ids) is
the state file, `server.state` (`STATE_VERSION`), not a resurrect save. A server
that finds one adopts it instead of restoring a save, and renames it aside
before loading, so a file that crashes it is not loaded again. The server
instance id in `TMXR` lets commands in adopted panes keep their pane.

## Protocol

Holders outlive upgrades, so a server meets holders older and newer than itself.
Versions are not negotiated yet: each side refuses a frame of any version but
`HOLDER_PROTOCOL_VERSION` (`read_holder_msg`), so raising it would strand
running holders ([open](backlog/holder-version-negotiation.md)).

- A message's layout never changes: a change is a new message behind a
  capability. Golden bytes pin the frames.
- Holder endpoints are owner-only whatever `socket-access` or `-S` say, named
  from a hash of the server's endpoint and the pane id, and each side checks the
  other's user.
- Flow control: the holder stops reading the terminal past a window of
  unacknowledged output. With no server it keeps reading and drops the oldest;
  after `Going` (an upgrade) it stops instead.
- Neither side blocks on the other: each connection has its own writer and
  queue.

## Upgrade and shutdown

- A client upgrades a server only when its own protocol is newer, over the
  frozen `TMXC` frame, and `kill-server` uses it too, so holders are closed
  across versions. A server that cannot be upgraded (`pane-holders` off, or one
  from before the frame) is reported as a protocol mismatch, and `kill-server`
  ends it.
- Attached clients are told to re-execute `tmxr attach` (`Detached`'s `exec`)
  and come back on the new binary.
- A server starts holders from the installed executable, its own path being gone
  after a package upgrade on some systems.
- On Windows a running holder locks its executable, `conpty.dll` and
  `OpenConsole.exe`, which would block a Scoop update, so holders run from a
  per-version copy in the cache directory; other versions' copies are removed. A
  separate holder package, and asking users to set Scoop's
  `ignore_running_processes`, were declined.
- The holder reports whether it runs the bundled ConPTY: that, not the server's
  own directory, decides passthrough for its pane.

## Platform findings

Each binds the holder's code.

- Windows' own ConPTY draws nothing until its startup `ESC[6n` is answered, so
  the holder answers that first one and removes it from the output. Whether this
  cures the [stray F3](backlog/windows-conpty-flakes.md) is not shown.
- The bundled ConPTY also sends `ESC[1t`, DA1, `?1004h` and `?9001h` at start,
  so a replay must not answer that DA1.
- portable-pty 0.9.0's Windows `kill` reports the opposite of what happened;
  `Pty::kill` turns it round, and `portable-pty` is pinned so a fix cannot turn
  it round again.
- A named pipe's server end loses unread data when it closes, so the holder
  flushes it before exiting, with a time limit.
- On Linux a program's exit does not end its output: a child that ignores SIGHUP
  keeps writing. Exit is reported after the end of the stream or a drain time.
  macOS is thought to revoke the terminal instead (read from XNU, not tested).
- A holder reads a connection it drops until its reader ends, or input sent just
  before the drop is lost.
