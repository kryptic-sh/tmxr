# tmux features tmxr lacks

2026-10-09

Mostly compared with tmux 3.6's sources, before the oracle moved to 3.8; not
run.

- Many format variables (compare tmux's `format_table` with `vars.rs`), and
  `display-message -v`; `display-message -a` lists tmxr's `vars::NAMES` only.
- `pane-colours` (a default palette under a program's): needs `Array` read by
  index, a sparse-array config form and `with_palette` falling back to it.
- The default copy-mode `C-r` / `C-s` binds (`defaults.toml`) do not pass
  `-I "#{pane_search_string}"`, as tmux's do.
- Control mode, with its client flags; the `active-pane` flag.
- Tagging and sort keys in the `choose-*` pickers.
- `status-bg` and `status-fg` keep any text, where tmux refuses `bad colour`.
- `command-alias`, `user-keys` and `codepoint-widths`.
- `-u` per client (UTF-8 whatever the locale).
