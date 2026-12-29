# Check the Windows client and holders on a real machine

2026-11-04

Only CI has run these; none was tried by hand on Windows.

- **Windows Terminal keys:** C-j, C-h, Ctrl+Enter and Ctrl+Backspace each firing
  their own bind; `C-4` to `C-7`; AltGr on German and Polish layouts; Alt with a
  letter; the keypad (`KP1`); Shift+Tab; F1-F12. If keys come as plain VT,
  conhost ignored `CSI ? 9001 h`.
- **Probe:** attaching takes no visible second and types no stray `[?61;…c` or
  `1;0;27;…_` into the pane; `#{client_theme}` follows the theme; OSC 11
  answers. Whether Windows Terminal 1.25 answers the kitty query through ConPTY.
- **Releases:** a program under kitty flags 1 and 2 (the e2e `key_log_fixture`)
  gets each release when the key is let go; also whether kitty sequences reach a
  Windows pane at all.
- **Extended keys:** whether ConPTY passes `CSI 27;…~` to a program that asked
  for extended keys (WSL, nvim).
- **Mouse:** click, double and triple click, drag, wheel (and sideways), past
  column 223, `mouse off` with a program asking, Quick Edit restored; in Windows
  Terminal and conhost, and drag-select in Claude Code.
- **Paste** bracketed in Windows Terminal; **resize** while attached and during
  `lock-client`; **lock and detach** give the console back.
- **conhost and ConPTY behind Alacritty or VS Code:** C-j, C-h, C-Space, C-^,
  C-\_ binds (releases once, too), AltGr bytes, Alt+numpad characters typed
  once, focus reports with `focus-events on`.
- **Nested and SSH:** a client inside a tmxr pane reads records.
- **Pane holders:** no run on a real machine is recorded, nor a `scoop update`
  with panes open.
- **Elevated programs:** `#{pane_current_path}` falls back to the start
  directory (expected, not checked).
