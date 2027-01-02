# A client made read-only cannot release its lock

2027-01-02

A writer made read-only while it holds a `wait-for -L` lock can no longer run
`wait-for -U`: `wait-for` is not in `cmds::access::READ_ONLY`, and its waiting
lists become read-only with it. A lock has no owner (`Channel` in `waits.rs`)
and `change_rights` leaves it held, so later `wait-for -L` lists wait until
another writer unlocks the channel.

It would take remembering who holds a lock and releasing it, or passing it on,
when that client loses its rights.
