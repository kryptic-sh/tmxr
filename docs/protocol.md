# Client/server protocol

The wire types are in `tmxr-proto` (`lib.rs`), the framing in `codec.rs`, the
endpoints in `socket.rs`. The holder protocol is separate:
[pane holders](pane-holders.md).

## Endpoint

A Unix domain socket, or a named pipe on Windows:

- Unix: `<base>/tmxr-<uid>/<label>`, `<base>` being `$TMXR_TMPDIR`, else
  `$TMPDIR`, else `/tmp`. Not `$XDG_RUNTIME_DIR`, as tmux does not use it
  either: logind removes it at the user's last logout, taking a detached
  server's socket with it.
- Windows: `\\.\pipe\tmxr-<username>-<label>`.

`-S <path>` wins over `-L <label>`, which wins over the socket named in `$TMXR`
(so a command run in a pane reaches its own server), then the label `default`.

## Access

- Unix: a label's directory is created `0700` and verified (owner, mode, not a
  symlink). A `-S` socket's directory is the user's choice, as in tmux.
- Windows: the pipe has a protected DACL for its owner and SYSTEM.
- `socket-access = "users"`, read once when the server starts, opens the
  endpoint to other local users. It cannot change later: `interprocess` creates
  each pipe instance from the listener's options, without `WRITE_DAC`.
- Every accepted connection is identified by the user its process runs as and
  admitted only when that is the owner, root or SYSTEM, or a user
  `server-access` names. A `server-access -r` user's clients, and an `attach -r`
  client, are read-only (`cmds::access::READ_ONLY`).

## Framing and messages

Each message is a little-endian `u32` length and a `postcard` body; a frame past
`MAX_FRAME` closes the connection, and nothing is allocated from a length past
it. Input and output of any size go in pieces (`STDIN_PIECE`).

A connection starts with a `Hello` each way, then the client sends one
`Command`. An attaching command turns the connection into an attached client;
any other gets one `CommandResult` and the connection closes.

- A protocol mismatch is reported with both versions, never tolerated.
- The events a client reads together travel in one `Input`, as tmux takes one
  read of its terminal: a menu or popup open when they arrive takes them.
- `Hello` carries the client's whole environment. The server keeps the
  `update-environment` names on the session and updates them when a client
  attaches or switches to it, so new panes get the attaching client's `DISPLAY`,
  `SSH_*` and the like.
- The client captures the mouse only at the level the server sends, so with
  `mouse off` the terminal's own selection works.

## Versioning

postcard encodes by position, so any change to a client type bumps
`PROTOCOL_VERSION` and the golden digest in `codec.rs`, which a test holds to a
sample of every message.

The control frame (`TMXC`, `control.rs`) is read before `Hello`, so a newer
client can ask an older server to upgrade or shut down. It is frozen.
