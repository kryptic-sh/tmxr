# `#{pane_current_command}` is cut to 15 characters on Linux

2026-10-29

`tmxr-term`'s `process_name` reads `/proc/<pid>/comm`, which Linux cuts to 15
characters. tmux's `osdep_get_name` reads argv[0] from `/proc/<pid>/cmdline` and
`parse_window_name` strips a leading `-` or `exec `, cuts at a space and takes
the basename. Changing it also renames every automatically named window on Linux
(a `#!` script shows its interpreter, a login shell `-bash`), so it wants its
own oracle cases first.
