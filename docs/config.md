# Config and commands

## Config file

`~/.config/tmxr/config.toml` (or `-f`), on every platform, deep-merged over the
embedded defaults (`crates/tmxr-config/defaults.toml`). A setting it gets wrong
is left out and named to the first client to attach; a file that is not TOML
gives the defaults. There is no `tmux.conf` reader: `--import-tmux-conf` prints
one as a config file.

`source-file` applies what a `.toml` file sets over the running server, as
tmux's runs a file's commands: named options, binds and hooks change, run-time
settings the file does not name stay, and a `[navigator]` or `[resurrect]`
section replaces its whole section. Any other file is read as tmux commands
(`cmds::source`). Sourcing never changes which file is the config.

## Option scopes

The file holds global values. As tmux's, options can also be set per session,
window and pane; an own value lies over what it inherits. Each option has one
table (`table::options_table!`), which its name picks. User options (`@name`)
are found pane, window, session, then global.

## Commands

`tmxr-command` parses tmux's command language once, for binds, the command
prompt, the CLI, `source-file` and shell bodies: tmux's quoting, `\;`, `{ }`
blocks, unique prefixes and `#{}` formats. Everything after `tmxr`'s own flags
goes to it verbatim, so the CLI has every server command without clap knowing
their flags.

- Clients are named by numeric id, not tty as tmux's.
- `set-buffer` format-expands its data, where tmux's stores it literally, so
  `prefix Y` copies `#{pane_current_path}` without a helper script.
- `if-shell` always runs its shell command in the background, so the caller gets
  its reply at once.
- Child processes (`run-shell`, `if-shell`, `copy-pipe`, `pipe-pane`, the lock
  command) start through `tmxr_term::child::command`, which keeps a detached
  Windows server from opening console windows; `clippy.toml` disallows
  `Command::new`.
