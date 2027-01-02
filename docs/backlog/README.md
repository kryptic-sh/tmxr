# Backlog

Open work only, one line per item: its title, linked to its file in this
directory, and its issue number if it has one. The commit that closes an item
deletes its file and its line.

## Waiting on the owner

- [Leave a read-only attach's size out, as tmux does](attach-read-only-size.md)
- [Keep the prompt's Tab menu, or follow tmux 3.8](command-prompt-tab-menu.md)
- [Keep kitty's text-key release under flag 2, or the spec's](kitty-release-under-flag-2.md)
- [Restyle the session picker after hjkl's](picker-restyle.md)
- [Settle where the publish secrets live](release-secrets.md)
- [Require `CI result` on `main`](require-ci-result.md)
- [Ask before restarting a restored pane's command](resurrect-confirm-restart.md)
- [Format `%c` and `%x` by the locale, as tmux does](strftime-locale.md)
- [Set `TERM_PROGRAM` in panes, or not](term-program.md)

## Panes and terminal

- [`#{pane_current_command}` is cut to 15 characters on Linux](pane-command-linux.md)
- [Terminal behaviour that differs from tmux](terminal-differences.md)
- [Count rows vt1k drops when the alternate screen closes](vt1k-deferred-resize-rows.md)

## Keys, mouse and clients

- [Keyboard probe edge cases](keyboard-probe-edges.md)
- [Keys and key names that differ from tmux](keys-tmux-differences.md)
- [A client with no controlling terminal never sees a resize](resize-without-controlling-tty.md)
- [Ask the terminal more outside Windows Terminal](windows-queries-outside-wt.md)

## Commands, options and server

- [`clear-history` leaves the pane in its mode](clear-history-keeps-modes.md)
- [A copy keeps naming a source pane that is gone](copy-mode-dead-source.md)
- [A hook's commands lose the hook after a wait](hook-commands-after-a-wait.md)
- [tmux features tmxr lacks](missing-tmux-features.md)
- [Options and hooks that differ from tmux](option-and-hook-differences.md)
- [Copy mode and process lookups cost more than they need](performance.md)
- [A server in a container refuses clients from outside it](server-in-a-container.md)
- [tmux behaviour not compared yet](unchecked-against-tmux.md)
- [A client made read-only cannot release its lock](wait-lock-read-only.md)

## Pane holders

- [The holder's fuzz target tests a model](holder-fuzz-model.md)
- [Holder protocol versions are not negotiated](holder-version-negotiation.md)
- [An upgrade replays a pane caught mid-sequence](upgrade-mid-sequence-replay.md)

## CI and tests

- [CI workflow cleanups](ci-cleanups.md)
- [One-off test failures under load](flaky-tests.md)
- [Try tmxr in more real terminals](real-terminal-checks.md)
- [Behaviour no test covers](test-gaps.md)
- [Code no review has read](unreviewed-code.md)
- [Windows ConPTY failures seen once or rarely](windows-conpty-flakes.md)
- [Check the Windows client and holders on a real machine](windows-hand-checks.md)
