# Give the refactor its go-ahead and the base64 call

2026-12-23

The [refactor plan](../plan/22-refactor.md) starts no slice past 1 until the
owner says so. It asks one question: keep `util.rs`'s own base64 in a `base64`
module (slice 31 as written), or use the `base64` crate, already in the lockfile
but a new direct dependency.

Recommendation: start it, with the crate, as the plan recommends.
