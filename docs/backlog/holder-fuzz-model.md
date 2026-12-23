# The holder's fuzz target tests a model

2026-12-23

`HolderSession` (`tmxr-proto` `holder_state.rs`) is used only by the fuzz target
`holder_session` and its own tests; the shipped holder
(`apps/tmxr/src/holder.rs`) shares only `OutputRing` with it.

- (a) Make the holder drive `HolderSession`, with its own design and review.
- (b) Delete the model and fuzz the holder's handling.

Recommendation: (a), so the target tests what ships.
