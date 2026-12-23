# Ask before restarting a restored pane's command

2026-12-18

Requested by the owner. `resurrect.rs` silently restarts programs in
`resurrect.processes` and drops every other command back to a shell. Wanted:
when a restored pane ran a command before close or reboot (say a `c` alias
running `claude`), ask yes or no whether to start it again.

To settle when building:

- The process's arguments hold the expanded command (`claude …`), not the alias
  (`c`): use `match->command` entries, or capture what was typed through shell
  integration (OSC 133 or shell hooks).
- One prompt per pane (in the restored shell or an overlay), or one listing
  every pane's command; and whether `resurrect.processes` entries still restart
  on their own.

Recommendation: one prompt listing the commands, restarting `processes` entries
as today, so a restore asks once and only about what it would have dropped.
