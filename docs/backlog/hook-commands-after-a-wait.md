# A hook's commands lose the hook after a wait

2027-01-02

What a hook runs after a `run-shell`, `if-shell` or `wait-for` runs from
`job_done`: the rest of the list, the branch `if-shell` picks and the command of
`run-shell -C`. That is outside `run_pending_hooks`, which alone sets `in_hook`,
`hook_ctx` and `hook_fired_by`. So these commands can fire further hooks
(`queue_hook_args`), and `#{hook_*}`, the event's payload (`HookFormat::args`)
and the hook's `#{command}` are lost to them.

It would take the hook's state carried with the waiting list (`Then`) and put
back while its rest runs.
