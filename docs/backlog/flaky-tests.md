# One-off test failures under load

2026-10-10

Each passed when run again, unless said; load decides most
([testing](../testing.md#habits-the-suite-depends-on)). Keep the output if one
recurs.

- `server did not start` under a full `cargo test` (Windows): the server opened
  its pipe after `SPAWN_TIMEOUT`. Why startup is that slow is not known. A busy
  pipe is not it, as interprocess waits.
- Timing checks: `run_shell_holds_its_command_list_and_reply`,
  `display_menu_runs_the_item_picked`,
  `display_popup_runs_a_command_over_the_panes`.
- `move_window_renumbers_and_replaces`,
  `alerts_follow_the_action_and_visual_options`,
  `remain_on_exit_failed_monitor_bell_and_rename_format`,
  `if_shell_picks_a_command_by_status_or_format` (2026-10-14),
  `word_separators_and_wrap_search_reach_copy_mode` (2026-10-18).
- `choose_tree_t_starts_from_its_target` at its 30 s timeout (2026-11-29).
- `keys_match_tmux` (Linux; 2026-10-26, 2026-10-29, 2026-11-02 against tmux 3.6,
  which may split keys sent in one write) and
  `tmuxs_pane_menu_works_from_the_prefix_and_the_right_button`.
- The oracle's `split_h_gives_the_new_pane_the_smaller_half` on macOS listed the
  panes as before the split (run 46168428474); the check may race.
- `socket-acl`: a first ubuntu failure (run 38057623410) stalled 34 s before
  "server closed the connection"; the later, fixed cause does not explain the
  stall.
- The full e2e suite run through `wsl.exe -e bash -lc` kills its session, twice
  restarting the VM; a guess is `detach-client -P`'s SIGHUP. Log to a file.
