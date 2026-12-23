# Keys and key names that differ from tmux

2026-11-10

Run beside tmux 3.6 unless noted; those the oracle knows are in
`known_divergences.toml`.

- Ctrl+Shift+a from an xterm terminal reaches a level 2 pane as `a`, tmux passes
  `A`; the encoder could send the shifted key for `KeyEncoding::Xterm`.
- At modifyOtherKeys level 2, `send-keys M-S-h` and `S-a` drop the Shift that
  tmux keeps (`Key` drops Shift beside a character, which binds must not see).
- No application keypad mode (DECKPAM) is tracked, so keypad keys never go as
  `ESC O M` and the like; modified keypad keys differ too (`M-KPEnter`, `M-KP1`,
  `S-KPEnter`, `encode.rs`'s keypad arm).
- `send-keys` sends nothing for `C-#` and `1` for `C-KP1`, where tmux types the
  name as text.
- `send-keys -K` takes any name style as one key and refuses `hello`, where tmux
  types each character (deliberate so far, for kitty and hjkl names).
- `Key::from_tmux_name` misses `Any`, `User0`, `0x41` and the `[NUL]` C0 names,
  and takes `F01` and `F+1` as F1.
- Binds on `C-H`, `C-A` and `S-Tab` never fire (no terminal tmxr reads sends
  them; tmux fires `C-H` for xterm's Ctrl+h with Caps Lock), yet `list-keys`
  marks them as needing kitty keys.
- `keys_without_legacy_form_need_extended_mode` (`encode.rs`) also pins `C-;`,
  which has one; the name no longer says all it checks.
