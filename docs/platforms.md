# Platforms

Linux, macOS and Windows are all first-class: CI runs the suite on each, and a
feature is implemented on every side or fails loudly on the missing one.
Releases build for Linux (gnu and musl) on x86_64 and aarch64, Windows x86_64
and Apple silicon; x86_64 macOS was dropped after 0.20.0. ABI constants that
moved between `windows-sys` versions are spelled out locally.

## Unix

- The socket is in `/tmp` by default ([protocol](protocol.md)). The server
  renews its ctime each hour against cleaners of old files: systemd-tmpfiles
  skips a live socket bound at its own path, but not one linked into place (as a
  `-S` socket is). A removed socket is bound again on `SIGUSR1`, as tmux's; each
  rebind leaves the old accept thread waiting on the removed socket, which
  `interprocess` cannot wake.
- A server started in a login session outlives it unless logind has
  `KillUserProcesses=yes`, as tmux's does.
- SIGTERM and SIGHUP end the server through its normal exit, which saves.

## Windows

- ConPTY re-renders output, merges sequences and swallows some private modes, so
  tests assert on screen contents, not byte streams.
- Passthrough needs the bundled ConPTY. Windows' own forwards a DCS but drops
  its `ESC \` (build 26300), so the release ships Microsoft's `conpty.dll` and
  `OpenConsole.exe` (`pkg/windows/fetch-conpty.sh`, pinned by hash), and
  passthrough is on only when both sit beside `tmxr.exe`. Builds from source do
  not have it. Tried with sixel on 2026-10-10: several images in a row are lost
  in Windows Terminal under tmux 3.6 too, so this is not tmxr's.
- Legacy conhost does not do OSC 52; the local clipboard covers it.
- Keyboard input: [keys](keys.md#windows).
