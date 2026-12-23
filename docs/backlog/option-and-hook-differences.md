# Options and hooks that differ from tmux

2026-10-16

- Global window user options exist at run time only (`Config::window_user`): the
  config file's `[options]` are session ones, so `--import-tmux-conf` puts
  `set -wg @x` there, and `customize-mode` lists only session ones.
- `show -s` lists only the server options tmxr has.
- `--import-tmux-conf` leaves out indexed array items (`x[3]`).
- A linked window reads its first session's options
  (`Server::window_session_options`), for `default-shell`, say.
- Notification hooks follow a change seen after each event (`notify::Watched`),
  so one fires once however often the thing changed in it, and a change made by
  a hook's commands fires nothing.
- The pane command behind automatic names refreshes at the shortest
  `status-interval` of any session, at least each second.
