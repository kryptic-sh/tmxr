# Behaviour no test covers

2026-10-16

- `start_job` reaching `job_failed` when a thread cannot start; `run-shell -b`'s
  error reaches only the server's log.
- With `mouse off`, the full-queue resends of mouse mode and cursor shape (shown
  by hand only).
- A release sent to a popup (needs `display-popup` running the key-log fixture).
- `command-prompt -k`, menu and choose-tree keys, and copy-mode tables with the
  kitty and hjkl key names.
- `send-keys -M` under a top status line or in a panned view.
- Synchronized input skipping a dead pane.
- A dead pane reading nothing after its `remain-on-exit-format` line.
- The hourly socket refresh being called, and the server's tick tidying format
  jobs.
- Another user refused by a holder's socket or pipe, and a squatted holder pipe
  name.
- The palette and colour re-query on resize (it would wait out
  `ASK_COLOURS_EVERY`).
- A dropped Windows connection's hang-up end to end (a unit test covers it);
  `conn::hang_up` flushes until the client reads everything, so a paused client
  keeps a writer thread blocked.
- The local clipboard on macOS and Windows, and on Linux in CI, which has no
  display.
- macOS cleaning `$TMPDIR` under a running server.
- The macOS release binaries past CI's smoke step; the `.apk`, last installed by
  hand at 0.9.0.
- `unsafe` `wait_exit` and `tty_name` run under no dynamic analysis (Miri cannot
  run the calls).
