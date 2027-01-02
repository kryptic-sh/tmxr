# Differences from tmux

Behaviour that is tmux's though it surprises, and differences kept on purpose.
Differences the oracle knows are in
`crates/tmxr-compat-oracle/corpus/known_divergences.toml`; open ones are in the
[backlog](backlog/README.md).

## tmux's, though it surprises

- `swap-window` moves to the swapped index with `-d` and stays without it, the
  opposite of tmux's manual.
- `C-r` in an incremental search does nothing: tmux parses the text after it as
  flags and drops the command, and so does tmxr.
- `show-options` quoting is tmux's, its doubled backslash included.

## Kept on purpose

- Session names may hold dots, which tmux turns into `_`. A target without `:`
  that names a dotted session is that session; write `:a.b` for window `a`, pane
  `b`.
- `join-pane -p` is not taken: tmux's reads its value from `-l`, so `-p` alone
  fails there too.
- A window cannot be linked twice into one session: windows are found by id
  within a session.
- `customize-mode` is a picker whose `Enter` puts the setting command in the
  prompt, not tmux's tree.
- `link-window` and `move-window` keep the marked pane's mark, where tmux drops
  it (which reads as a tmux bug).
- `session_bell_flag`, `session_activity_flag` and `session_silence_flag` are
  set when any window has the alert; tmux looks at one (the owner, 2026-10-22).
- `window-status-activity-style` and `-bell-style` default to `default`, not
  `reverse`, which would change tmxr's theme.
- `terminal-features` and `extended-keys` take effect on attached clients at
  once, as `kitty-keys` does.
- `usstyle` is not listed under `terminal-features`: tmux's default gives no
  terminal it, and `show -s` is compared with tmux's.
- tmux reads a DA2 type as a `char`, wrapping past 255; tmxr reads the number.
- A layout nested past `MOST_NESTED` splits is refused, to bound the recursive
  parse.
- Prompts and pickers take keys read with the key that opened them, so a command
  typed in one go reaches the prompt; tmux's prompt does not.
- A loop over sessions from a command client marks none current; tmux 3.6
  crashes there.
- A read-only client may also run commands that only look, unlike tmux's 3.6,
  but none of its commands acts on another client, changes a session's current
  window, directory or environment, or runs `#(…)`. Its terminal reports, its
  size and `switch-client -r` still count
  ([read-only clients](protocol.md#read-only-clients)).
- Standard input for `load-buffer -` and `-I` is taken up to `STDIN_MAX_BYTES`;
  past it the command fails.
- Client flags `-f` takes only `read-only`, `ignore-size` and
  `no-detach-on-destroy`: the rest need control mode or a per-client active
  pane.
- Flags accepted that change nothing, because what happens anyway is the same:
  `customize-mode -N`, `-v` on splits and joins, `rotate-window -U`,
  `choose-tree -s`, `set-option -s`, and `-Z` on the pickers, which are
  full-screen already.
