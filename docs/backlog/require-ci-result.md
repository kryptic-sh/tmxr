# Require `CI result` on `main`

2026-11-28

`ci.yml`'s `CI result` fails unless every job the scope chose succeeded, so it
is the one check to require. A ruleset on `main` blocks deletion and
force-pushes but requires no status check (checked 2026-12-24), and the owner
pushes to `main` directly.

- (a) Leave it unrequired.
- (b) A ruleset requiring `CI result`, with the owner as a bypass actor, so pull
  requests are gated and direct pushes still work. The `main` ruleset has no
  bypass actor today, so one has to be added.

Recommendation: (b), so a Dependabot or outside pull request cannot merge red.
