# Keyboard probe edge cases

2026-11-10

`Keys::probe` in `tmxr-client` (`terminal/probe.rs`); found by reading.

- After a probe times out, a `lock-client`, `suspend-client` or lock-after-time
  can start a new one before the late answers arrive, and the stale DA1 ends it
  with partial answers.
- A hand-over whose probe times out leaves its flags answer to arrive later, and
  the reader then takes the kitty protocol to be on after it was popped.
- After `Guard::hand_over` pops tmxr's flags, the terminal is taken to have none
  beneath, though the program that ran the client may have pushed some.
- Keys the reader had queued when told the protocol changed are folded (xterm's
  Meta into Alt) under the new setting.

The last two have no test that fails without them.
