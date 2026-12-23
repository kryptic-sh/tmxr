# Keep the prompt's Tab menu, or follow tmux 3.8

2026-11-27

The command prompt completes with Tab and offers menus, with `target` and
`window-target` prompt types, as tmux 3.6 did. tmux 3.8 has only the `command`
and `search` types and completes command names inline, with no menu and no
session or window names. The corpus cases (`prompt_tab_*`,
`command_prompt_tab_completes_as_tmux`) are in `known_divergences.toml`, marked
`tmux 3.8: no Tab completion menu`. Parked by the owner (2026-11-27); the
[refactor plan](../plan/22-refactor.md) keeps the menu.

- (a) Keep the menu as a deliberate difference: no work.
- (b) Follow 3.8: drop the menu and target types from `overlay/prompt.rs` and
  add inline completion (medium, and drops a feature).

Recommendation: (a), as (b) costs work to take a feature away.
