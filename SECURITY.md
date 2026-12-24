# Security Policy

## Supported versions

tmxr is pre-1.0. Only the latest published release receives security fixes;
older releases are best-effort.

## Reporting a vulnerability

**Do not open a public GitHub issue for security reports.**

Email `mxaddict@kryptic.sh` with:

- Affected crate(s) and version(s)
- Description of the issue and impact
- Reproduction steps or proof-of-concept
- Disclosure timeline preference

Acknowledgment within 72 hours. Coordinated disclosure window is typically 30
days from acknowledgment, extendable for complex issues.

## Threat model

A tmxr server runs programs and accepts commands on your behalf, so anything
that can talk to its socket can run code as you. A client hands its server its
environment and what you type, and runs what it is told to on detaching, so it
checks its server too. The design ([docs/protocol.md](docs/protocol.md)):

- Unix: a label's socket (`-L`, or the default) lives in a per-user directory
  created `0700`. The server, and the client before it connects, verify it
  (owner, mode, not a symlink). The server checks the uid of every client, and
  the client the server's before it sends anything.
- Windows: a label's named pipe is created for the current user only. The server
  checks the user of every client. At a label's pipe the client, before it sends
  anything, checks that the pipe was created by its user or by an elevated
  process, and that the server process runs as its user; where an elevated
  server's process cannot be inspected, it takes the pipe only if that grants
  nothing to any account but the client's and `SYSTEM`.

`socket-access = "users"` opens an endpoint to other local users, and the server
admits only those `server-access` names.

The exception to the client's check is a server you name: a `-S` path, or a
`$TMXR` value, that is not one of your own label sockets may be another user's,
which is how `server-access` is used, and the client trusts it as named. (On
Windows, a named pipe that your user owns is taken only from a process of
yours.) Name only a server whose owner you trust.

Config files can bind keys to `run-shell`; treat a `config.toml` like a shell
script you are about to run.

## Dependencies

`cargo deny` and `cargo audit` run in CI on every push to `main` and every pull
request, checking RUSTSEC advisories along with the license and source rules in
[`deny.toml`](deny.toml). Dependabot opens grouped dependency PRs weekly (see
[`.github/dependabot.yml`](.github/dependabot.yml)).
