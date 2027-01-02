# A copy keeps naming a source pane that is gone

2027-01-02

After the source of a `copy-mode -s` closes, `refresh-from-pane` reads the pane
itself, but `CopyMode::carry_over` (`copy/mod.rs`) copies the old `source` onto
the fresh copy, so `source` no longer names what is shown.

A user sees nothing of it today: its only reader is `refresh-from-pane`, which
falls back to the pane again while no such pane exists, and pane ids are not
reused. It would take `carry_over` leaving `source` to the fresh snapshot.
