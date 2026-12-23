# A nested tmxr reports the kitty tier under `kitty-keys off`

2026-11-10

The outer pane's emulator answers `CSI ? u` with `CSI ? 0 u` while ignoring
every push (`tmxr-term`'s `emulator.rs`), so an inner client sees a kitty
terminal and pushes flags the outer server drops. Keys still work; the tier, and
so `list-keys`'s marks, are wrong. Read, not tested.

- (a) A pane under `kitty-keys off` does not answer, as a terminal without the
  protocol; programs that send DA1 behind the query lose nothing.
- (b) The inner client learns it from tmxr's own signal, which helps only tmxr.

Recommendation: (a), as it needs no signal of tmxr's own and helps any client.
