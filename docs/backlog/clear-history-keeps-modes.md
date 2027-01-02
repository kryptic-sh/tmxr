# `clear-history` leaves the pane in its mode

2027-01-02

tmux's `clear-history` leaves every mode of the target pane, with or without
`-H`, before it clears (`window_pane_reset_mode_all` in `cmd_capture_pane_exec`,
3.8). tmxr's arm in `cmds/pane.rs` leaves the pane in copy, view or clock mode,
so copy mode goes on showing, and can copy from, the history that was just
cleared.

It would take leaving the modes in that arm, the copy saved under view mode
included. `copy::forget_links` then only matters to `copy-mode -s` copies in
other panes.
