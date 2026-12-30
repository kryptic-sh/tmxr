# Known issues

Faults met here that we cannot fix ourselves: a bug in a compiler, linker,
driver, operating system, CI runner or dependency.

## Hosted macOS arm64 runners are not acquired

**Affects** jobs on `macos-latest` (hosted macOS arm64 runners), seen
2026-12-30.

**Looks like** the job stays queued with no runner for about 16–21 minutes and
is then cancelled, with the annotations

- `The job was not acquired by Runner of type hosted even after multiple attempts`
- `Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times.`

**Cause** GitHub's hosted macOS arm64 pool was short of capacity. Inferred from
the annotations; GitHub's status page reported no incident.

**Avoid it** rerun the failed jobs (`gh run rerun <id> --failed`) until a runner
is acquired. The rest of the run finishes normally; only the job's dependents
are skipped.

**Upstream** not reported; none known.

**Delete when** hosted macOS arm64 jobs stop timing out in the queue; unknown,
check at the next release.
