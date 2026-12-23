# Set `TERM_PROGRAM` in panes, or not

2026-10-10

tmux sets `TERM_PROGRAM=tmux` and `TERM_PROGRAM_VERSION` in every pane
(`environ.c`); tmxr sets neither, so a pane started from WezTerm says WezTerm,
and programs keying features off it talk to WezTerm as if directly. tmxr sets
`TMXR`, not `TMUX`, and answers XTVERSION as `tmxr <version>`.

- (a) Set `TERM_PROGRAM=tmxr`: consistent with XTVERSION; no program knows it.
- (b) Set `TERM_PROGRAM=tmux`: programs treat it as tmux, which `TMXR` over
  `TMUX` avoids.
- (c) Leave the outer terminal's value.

Recommendation: (a), which stops the outer terminal's value leaking in.
