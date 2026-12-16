# 03 — Client/server protocol

## Transport

`interprocess::local_socket`:

| Platform | Endpoint                                                                                |
| -------- | --------------------------------------------------------------------------------------- |
| Linux    | `$TMXR_TMPDIR` or `$TMPDIR` or `/tmp`, then `tmxr-<uid>` (dir `0700`), socket `<label>` |
| macOS    | `$TMXR_TMPDIR` or `$TMPDIR/tmxr-<uid>` (dir `0700`), socket `<label>`                   |
| Windows  | named pipe `\\.\pipe\tmxr-<username>-<label>`                                           |

Not `$XDG_RUNTIME_DIR`, as tmux does not use it either: logind removes it when
the user's last session ends, taking the socket of a detached server that
outlives the logout.

`-L <label>` picks the label (default `default`); `-S <path>` gives an explicit
socket path (on Windows, a pipe name). Precedence: `-S`, then `-L`, then the
`TMXR` environment variable's socket (so a command run inside a pane talks to
_its_ server), then the default.

### Access control

- Unix: a label's directory is created `0700` and verified (owner, mode, not a
  symlink) — the same treatment as `buffr`'s single-instance socket. A `-S`
  socket's directory is the user's choice, as in tmux.
- Windows: the pipe is created with a protected DACL granting its owner and
  SYSTEM.
- `socket-access`, read when the server starts, opens the endpoint further:
  `users` makes the socket file `0666` and adds read/write for authenticated
  users to the pipe's DACL. It is fixed at start because the pipe's DACL is:
  `interprocess` creates each new pipe instance from the listener's options,
  without `WRITE_DAC`, and holds its lock while waiting for a client, so neither
  the server nor the accept thread can change it afterwards.
- Every accepted connection is identified by the user its process runs as (the
  peer's uid from `SO_PEERCRED` / `getpeereid`; on Windows the SID in the token
  of the process `GetNamedPipeClientProcessId` names) and admitted only when it
  is the owner, root or SYSTEM, or a user `server-access` named. Others are
  dropped before the server sees them. A `server-access -r` user's clients, and
  an `attach -r` client, are read-only: their input reaches no pane and their
  commands are limited to `cmds::access::READ_ONLY`.

## Framing

Each message is `u32` little-endian length + `postcard`-encoded body. Frames
over `MAX_FRAME` (16 MiB) are a protocol error and close the connection — the
reader never allocates from an untrusted length beyond the cap.

## Handshake

A connection starts with a `Hello` each way, then the client sends one
`Command`:

```rust
ClientMsg::Hello(Hello {
    protocol: u32,                  // PROTOCOL_VERSION, bumped on any wire change
    version: String,                // CARGO_PKG_VERSION, for messages
    cwd: String,                    // default -c for new sessions
    pid: u32,                       // client pid (#{client_pid})
    env: Vec<(String, String)>,     // the client's whole environment
    terminal: Option<TerminalInfo>, // { cols, rows, xpixel, ypixel, term, job_control, tty, colour_answers }; None = cannot attach
})
ServerMsg::Hello { protocol: u32, version: String, pid: u32 }
```

A protocol mismatch is reported to the user with both versions and a hint
(`tmxr kill-server` after upgrading), never silently tolerated.

## Messages

```rust
struct TerminalInfo {
    cols: u16,
    rows: u16,
    xpixel: u16,          // outer terminal pixel width (TIOCGWINSZ), 0 if unavailable
    ypixel: u16,          // outer terminal pixel height (TIOCGWINSZ), 0 if unavailable
    term: String,         // $TERM of the outer terminal
    job_control: bool,    // client can suspend itself (Unix job control)
    tty: String,          // terminal device (#{client_tty}), empty if none
    colour_answers: bool, // client reads OSC 4/10/11 answers while attached
}

struct KeyboardReport {
    kitty: bool,             // terminal answered the kitty keyboard query before DA1
    version: Option<String>, // XTVERSION reply, e.g. XTerm(390)
    secondary: Option<u16>,  // first parameter of DA2 (e.g. 77 for mintty)
    modify_other_keys: bool, // client can toggle xterm modifyOtherKeys
}

enum ClientMsg {
    Hello(Hello),
    Command(Vec<String>),                   // argv after `tmxr`; empty = default command
    Input(Vec<ttyr::event::Event>),         // key, mouse, paste, focus, resize, colour reports: one read's
    Resize { cols: u16, rows: u16, xpixel: u16, ypixel: u16 }, // terminal resize with pixel dimensions
    TerminalColours { fg: Option<u32>, bg: Option<u32> }, // its terminal's, asked at attach
    Keyboard(KeyboardReport),               // terminal's keyboard probe reply
    Detach,                                 // terminal hangup
    Resumed,                                // back from suspend-client or lock: redraw everything
    LockFailed(String),                     // the lock command failed: why
    Stdin(Vec<u8>),                         // stdin piece, ahead of a `load-buffer -` command
}

enum MouseMode {
    Off,    // capture off: terminal keeps its own selection
    Normal, // presses, releases and wheel (mode 1000 + SGR 1006)
    Button, // plus motion while a button is held (mode 1002 + SGR 1006)
    Any,    // plus all motion (mode 1003 + SGR 1006)
}

enum ServerMsg {
    Hello { protocol: u32, version: String, pid: u32 },
    Attached,                       // the command attached; Output follows
    Output(Vec<u8>),                // bytes for the client's terminal (frame diff, OSC 52, bell)
    CommandResult { status: i32, stdout: String, stderr: String },
    Detached { reason: String, hangup: bool, exec: Option<Vec<String>> }, // detach, session killed, server exit
    Mouse(MouseMode),               // mouse capture level (`mouse` option or focused program's mode)
    FocusEvents(bool),              // request focus reports or not (`focus-events` option)
    KeyboardFlags(u8),              // kitty keyboard protocol flags to request
    ExtendedKeys(bool),             // enable or disable xterm modifyOtherKeys level 2
    Suspend,                        // stop the client (suspend-client)
    Lock { command: String },       // lock the client with `lock-command`
}
```

Notes:

- An attaching command (`attach`, `new` without `-d`) turns the connection into
  an attached client, answered with `Attached`; any other command gets one
  `CommandResult` and the connection closes.
- `ttyr` events go over the wire as-is (`ttyr`'s `serde` feature), so key
  decoding happens once, in the client, with `ttyr`'s per-platform backends. The
  server never parses terminal input bytes. The events the client reads together
  go in one `Input`, as tmux takes one read of its terminal: a menu, popup or
  `display-panes` open when they arrive takes them, and one that an event among
  them opens does not see the rest (`Server::inputs`).
- `Output` is opaque to the client. Keyboard protocol support is reported via
  `Keyboard(KeyboardReport)` and controlled via `KeyboardFlags` /
  `ExtendedKeys`, and colour-query support via `TerminalInfo::colour_answers`;
  other terminal output features are not negotiated (colours follow
  `rgb-colour`, and OSC 52, OSC 8 hyperlinks and DECSCUSR / OSC 12 / 112 go to
  every terminal).
- `suspend-client` sends `Suspend`: the client restores its terminal, stops
  itself with `SIGTSTP`, and once the shell continues it re-enters raw mode and
  sends `Resumed`, on which the server repaints. Only a client whose hello says
  `job_control` (Unix) is asked; on Windows the command fails.
- The client captures the mouse only when told: the server sends
  `Mouse(MouseMode)` with the client's first frame and again whenever the
  required capture level changes (`Any` with `mouse on`, or the focused
  pane/popup/menu's requested mode with `mouse off`), so with `mouse off` the
  terminal's own selection works without Shift when no program asked for the
  mouse, and otherwise reports only the tracking level the program asked for.
- `Hello.env` carries the client's whole environment. The server keeps the names
  listed in `update-environment` on the session it creates, and updates them
  when a client attaches or switches to it (`attach-session`, `new-session -A`,
  `switch-client`; not with `-E`), marking one the client lacks as removed, so
  new panes get the attaching client's `DISPLAY`, `WAYLAND_DISPLAY`, `SSH_*`, …,
  like tmux. It reads `TMXR_PANE` from a command client to resolve its default
  target.

## Versioning rule

Any change to a wire type bumps `PROTOCOL_VERSION`. A test serialises a fixed
sample of every message and compares against checked-in bytes, so an accidental
wire change fails CI rather than at a user's attach.
