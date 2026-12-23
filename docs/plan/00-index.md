# tmxr plan — index

tmxr is a tmux-style terminal multiplexer for Linux, macOS and Windows: a tmux
alternative built on the kryptic-sh house crates, client/server like tmux,
shipping the owner's tmux config as its defaults.

Section numbers are document identity. Build order is
[15-milestones.md](15-milestones.md).

| #   | Section                                                        | Covers                                                                                                        |
| --- | -------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| 00  | [00-index.md](00-index.md)                                     | This list                                                                                                     |
| 01  | [01-overview.md](01-overview.md)                               | Goals, baseline, MVP scope, non-goals, decisions, naming                                                      |
| 02  | [02-architecture.md](02-architecture.md)                       | Processes, workspace crates, server/client internals, dependencies                                            |
| 03  | [03-protocol.md](03-protocol.md)                               | Transport, access control, framing, handshake, messages, versioning                                           |
| 04  | [04-panes-and-terminal.md](04-panes-and-terminal.md)           | PTYs, terminal emulation (vt1k), key/mouse encoding, process inspection, pane lifecycle                       |
| 05  | [05-sessions-windows-layout.md](05-sessions-windows-layout.md) | Model, ids/indices, targets, hjkl-layout mapping, sync panes, multi-client                                    |
| 06  | [06-keys-and-bindings.md](06-keys-and-bindings.md)             | Key tables, the full default bind table, vim/hjkl navigation                                                  |
| 07  | [07-rendering-status-theme.md](07-rendering-status-theme.md)   | Compositor, Tokyo Night theme, status line layout                                                             |
| 08  | [08-copy-mode.md](08-copy-mode.md)                             | vi copy mode, engine choice, clipboard                                                                        |
| 09  | [09-session-picker.md](09-session-picker.md)                   | Fuzzy session/window picker on hjkl-picker                                                                    |
| 10  | [10-config-and-commands.md](10-config-and-commands.md)         | TOML config, tmux command language, formats, CLI                                                              |
| 11  | [11-resurrect.md](11-resurrect.md)                             | Save/restore sessions, auto-save, restore on start                                                            |
| 12  | [12-platforms.md](12-platforms.md)                             | Per-platform behaviour table                                                                                  |
| 13  | [13-testing.md](13-testing.md)                                 | Unit, in-process integration, PTY end-to-end                                                                  |
| 14  | [14-ci-and-release.md](14-ci-and-release.md)                   | CI checks now, release pipeline later                                                                         |
| 15  | [15-milestones.md](15-milestones.md)                           | Build order and exit checks                                                                                   |
| 16  | [16-open-questions.md](16-open-questions.md)                   | Provisional decisions awaiting the owner's call                                                               |
| 17  | 17-tmux-3-8-corpus (done)                                      | Retargeting the oracle from tmux 3.6 to 3.8 (done; what is left is in the backlog)                            |
| 18  | 18-kitty-keyboard (done)                                       | Full kitty keyboard protocol with a plain-input fallback (done)                                               |
| 19  | [19-pane-holders.md](19-pane-holders.md)                       | Pane holders, so an upgrade keeps the panes running (phases 1–6 done; phase 7 measure & make default pending) |
| 20  | [20-fuzzing.md](20-fuzzing.md)                                 | Coverage-guided fuzzing of every parser, in CI, and in vt1k and ttyr (phases 1–3 done; 4 with the holders)    |
| 21  | 21-ascii-and-colour (done)                                     | Terminals without colour or Unicode: `rgb-colour none` and `auto`, `glyphs` (done)                            |
| 22  | [22-refactor.md](22-refactor.md)                               | File sizes, seams, names and Rust idiom: the refactor plan (slice 1 done)                                     |
