# Terminal behaviour that differs from tmux

2026-11-02

Found by review and by reading; decide each, or keep it on purpose.

- A synchronized-output hold lasts through redraws that end tmux's (OSC 4, 10,
  11, 104, copy mode, a full client redraw), and DECRQM `?2026` says so. A
  palette change mid-hold recolours the held frame, and leaving copy mode
  returns to it where tmux shows the live screen.
- `?2031` after `CSI ?2031h` answers 2 (tmux 1; tmxr never sends `?997`
  unasked); `?12` after `CSI ?12l` with a blinking `cursor-style` answers 1
  (tmux 2); `CSI ?1:2$p` is answered (tmux refuses); `CSI ?70000$p`
  echoes 65535.
- A pane's mode 2031 is not kept, so it gets no theme reports.
- A pane made taller takes back any history row, blank ones once the history has
  dropped rows; tmux takes back only rows scrolled since the last clear
  (`hscrolled`). Not compared.
- `capture-pane` works out a line's length from what was written, not its whole
  history, and `-t` counts an erased cell as unwritten.
- `split-window -I` and `display-message -I` read all input before showing it.
- Output is drawn while a message shows, where tmux holds it; with `status off`
  and `status-position top`, tmux draws the window a row down after a full
  redraw.
- A prompt mark stays on its line number when a scroll region or a line insert
  moves lines within the screen, where tmux's moves with the line.
- With `rgb-colour none`, a `48;5;0` background stays plain, a reversed `38;5;7`
  cell stays reversed and `38;5;8`-`15` are bolded, unlike tmux (`backend.rs`
  `colourless`).
- Links go to every client, where tmux asks `terminal-features`; the cursor
  colour, and OSC 112 on leaving, too.
- Underline colour goes with the styles, where tmux sends it only under
  `usstyle`.
