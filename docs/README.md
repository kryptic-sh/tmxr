# Documentation

- [Backlog](backlog/README.md): open work.
- [Plans](plan/README.md): what is being built, in order.
- [Known issues](known-issues.md): faults outside our code — toolchains,
  drivers, CI runners, dependencies.

Topic docs, each with what it covers:

- [Architecture](architecture.md): processes, server threads, model, naming.
- [Protocol](protocol.md): the socket or pipe, access and the messages.
- [Pane holders](pane-holders.md): keeping panes across a server restart.
- [Panes and terminal emulation](terminal.md): vt1k, programs, process
  inspection.
- [Keys](keys.md): key tables, the navigator, keyboard protocols, Windows input.
- [Rendering](rendering.md): frames, theme, status line, pickers, copy mode.
- [Config and commands](config.md): the config file, option scopes, commands.
- [Save and restore](resurrect.md): resurrect.
- [Platforms](platforms.md): Unix and Windows specifics.
- [Testing](testing.md): test layers and fuzzing.
- [CI and release](ci.md): the pipeline and the release.
- [Differences from tmux](tmux-differences.md): what surprises, and what differs
  on purpose.
