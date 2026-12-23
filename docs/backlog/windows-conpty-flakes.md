# Windows ConPTY failures seen once or rarely

2026-10-10

- An Enter sent before the shell's first read stalled about 1 in 100 cmd panes
  (2026-10-10), none of 300 on 2026-11-04; one more Enter ran the line.
- A pane's program may read one stray F3 at start (guessed, not reproduced):
  CI's bundled-ConPTY job saw `^[OR` (2026-11-04). ConPTY asks `ESC[6n` and a
  late reply reads as F3; answering it from the reader thread is a fix to weigh.
- `a_32_bit_programs_directory_is_read` once read `System32` (run 38044583669);
  probably an orphan with a reused parent pid, fixed the same day, not
  confirmed. If it recurs, log which process `current_dir` read.
