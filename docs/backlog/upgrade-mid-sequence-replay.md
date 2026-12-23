# An upgrade replays a pane caught mid-sequence

2026-12-24

`Server::save_state` writes a pane's snapshot only if `Emulator::snapshot`
accepts it then: not mid-sequence (`is_idle`) and with no effects waiting
(`has_pending_effects`). Otherwise the new server replays the holder's ring, and
history older than the ring is lost. The design was to keep the output number of
each pane's last idle point and snapshot there. A pane writing as the upgrade
happens can be caught so. Found by reading; to fix, keep that number (and the
state at it) as output is processed.
