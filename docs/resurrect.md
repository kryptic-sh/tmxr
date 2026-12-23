# Save and restore

`resurrect` saves and restores sessions, as tmux-resurrect with tmux-continuum's
auto-save and restore (`crates/tmxr-server/src/resurrect.rs`).

- Saved: sessions, windows, layouts, zoom, links, each pane's directory, title
  and foreground program. Not saved: pane contents, session options, session
  groups (a group restores as linked windows).
- A pane restarts its program if it is in `resurrect.processes`, with its
  arguments only if also in `resurrect.restore-args`: re-running any saved
  command line is how a restore does something destructive twice. `sqeel` is in
  the first list only, as its arguments can hold a connection string's password.
  Arguments that are not UTF-8 are not saved. `~text` and `match->command`
  entries match the command line, as tmux-resurrect's.
- Saves are pretty JSON, since people hand-edit them, one directory per socket
  under `<data dir>/tmxr/resurrect/`, so a throwaway `-L` server never touches
  the main one's. A save of another version is refused.
- Saves happen on a key, every `auto-save-minutes`, and when the server exits,
  including SIGTERM, SIGHUP and a Windows logoff; an automatic one only when
  something changed.
- With `restore-on-start` a new server restores the last save before serving any
  client. A session that already exists is skipped, and a missing directory
  falls back to the home directory and is reported.
- A restored program that titles itself wins over the saved title; Windows'
  ConPTY reports cmd's title as it starts, so a saved one barely shows there.
