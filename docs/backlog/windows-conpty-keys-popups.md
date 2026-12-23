# Popups send C-h and C-j raw on Windows

2026-11-02

`popup.rs`'s `send_key` never calls `conpty_key`, which a pane's `write_key`
does, so C-h and C-j there reach a Windows program as 0x08 and 0x0a, which its
ConPTY reads as Ctrl+Backspace and Ctrl+Enter. Also not checked: whether ConPTY
passes `CSI 27;…~` to a program that asked for extended keys (WSL, nvim).
