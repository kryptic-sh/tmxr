# Keys

Key tables are tmux's: `root`, `prefix`, `copy-mode-vi`, `copy-mode` and any
made with `switch-client -T`. The defaults, every bind with a note so
`list-keys -N` shows them all, are in `crates/tmxr-config/defaults.toml`: tmux's
own binds, the owner's config and its plugins. Key names are tmux's; kitty's and
hjkl's forms are read too.

Choices that differ from the tmux config or tmux:

- `prefix x` toggles `synchronize-panes`, as the config does, so kill-pane moved
  to `prefix X`.
- `MouseDown1Status` opens the session picker on the session's name in the
  status line, and is tmux's elsewhere (the owner, 2026-11-18).
- `prefix y` is `copy-command-line`: with OSC 133 prompt marks it copies from
  the mark; without them it moves to the line's ends with the shell's own keys,
  which is wrong in a shell bound differently, as tmux-yank's is.
- tmux's `1`-`9` (vi) and `M-1`-`M-9` (emacs) copy-mode "(repeat)" prompts are
  not bound: copy mode takes counts directly.

## The vim and hjkl navigator

`C-h/j/k/l` and `C-\` run `navigate-pane`: where the pane's foreground program
matches `navigator.pattern` the key goes to it, else focus moves. It replaces
vim-tmux-navigator. The editor hands the move back at its edge: hjkl runs
`tmxr select-pane` when `$TMXR` is set, and nvim uses
[tmxr-navigator.nvim](https://github.com/kryptic-sh/tmxr-navigator.nvim). CI
checks both handoffs.

## Keyboard protocols

Each attached client gets a tier (`keyboard::tier`): the kitty keyboard protocol
where its terminal answers the query and `kitty-keys` is on, else xterm's
modifyOtherKeys where the terminal has tmux's `extkeys`, else legacy bytes.

A release reaches the program its press did. A terminal that reports none has
each press released at once, so a program that asked for releases never sees a
key stuck down; whether a release comes is told by the key
(`KeyEncoding::Windows`), not by the client, which cannot know what ConPTY will
send. A lone Escape is held for `escape-time`, kitty's and a Windows console's
too, as tmux holds every one. Before that, a client reading its terminal's bytes
holds an `ESC` for `ESCAPE_TIMEOUT` (`PROBE_ESCAPE_TIMEOUT` while it probes the
terminal), so that a reply split across reads is not read as typing.

The pickers' and the prompt's own keys are in no key table and cannot be
rebound.

Declined:

- `kitty-keys always` (the owner, 2026-11-09): the protocol is one a program
  asks for, and kitty encoding sent to one that did not breaks it.
- kitty's lock modifiers (`caps_lock+`, `num_lock+`) in key names: a bind on one
  would make every key typed with it on miss its own bind.
- A `releases` field in `KeyboardReport`, for the reason above.
- Folding xterm's Meta into Alt by `KeyEncoding`: kitty's Meta+Up is tagged
  `Legacy` too, so the client folds by whether the protocol is on.

## Windows

Under Windows Terminal (`WT_SESSION` set, `TMXR` not) the client asks for VT
input with win32-input-mode; elsewhere it reads the console's key records, which
carry releases, AltGr and the keypad that conhost's VT input would lose (VT
input everywhere was declined for that). `WT_SESSION` is inherited, so a client
run over SSH from Windows Terminal takes itself to be in it.

A terminal's bytes for C-j, C-h, NUL, 0x1e and 0x1f reach a console as
Ctrl+Enter, Ctrl+Backspace and Ctrl+Shift chords, so outside Windows Terminal
the client reads those chords back (`ConsoleBytes`). A real Ctrl+Enter there is
C-j too: the records do not say which they came from. The other way, C-h and C-j
go to a Windows pane or popup in win32-input-mode (`encode::conpty_key`), as
ConPTY reads their bytes as Ctrl+Backspace and Ctrl+Enter.
