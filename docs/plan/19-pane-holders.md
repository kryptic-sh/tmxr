# 19 — Pane holders: make them the default

## Status

Phases 1 to 6 are done, and `pane-holders` shipped in 0.20.0, off by default.
The design and what was found on the way are in
[pane holders](../pane-holders.md). Asked for by the owner (2026-11-27). Phase 7
is open.

## Phase 7

Measure output throughput, key latency and memory per pane with and without
holders, one process per pane included, in a quiet window; size the output ring
(`DEFAULT_RING_CAPACITY`) from the numbers. Turn `pane-holders` on by default
once the numbers and a release's use allow it.
