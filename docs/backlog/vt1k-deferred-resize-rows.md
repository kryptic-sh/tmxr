# Count rows vt1k drops when the alternate screen closes

2026-11-29

vt1k 0.2.2's `alternate_off` runs its deferred resize with no row callback, so
history rows lost then never reach tmxr's `dropped` count, and prompt marks and
history times can drift. Found by reading. A fix is parked on vt1k's
`park/alt-screen-fixes` branch with `Screen::pending_reflow`, which would let
`Emulator::snapshot` stop cloning the screen to see a pending rewrap. Waits on
that vt1k release, then a test here.
