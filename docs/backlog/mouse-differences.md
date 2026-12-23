# Mouse and special keys a pane gets differently from tmux

2026-11-02

Reproduced or read against tmux 3.8.

- Mouse buttons 8 and 9 (back and forward) never reach a program: `encode_mouse`
  drops them and the mouse keys stop at button 3. ttyr 0.3.1 reports them now,
  so nothing blocks it.
- With `mouse off`, a drag into another pane sends the first motion there, which
  tmux drops.
- A drag past a pane's edge is clamped to it, where tmux drops it, and the
  one-byte mouse form keeps Shift on a release.
- A pane without kitty keys gets nothing for `CSI E` (keypad 5) or F13 and up,
  where tmux passes them.
