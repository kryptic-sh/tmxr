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
- A client checks the server at one of its own label sockets, however it was
  named (`-L`, `-S` or `$TMXR`): on Unix a path in a directory `tmxr-<uid>`, on
  Windows a pipe `tmxr-<username>-…`. Before it connects it verifies that
  directory as the server does, and before it sends a byte, that the server's
  process runs as its user; on Windows also that the pipe's owner is its user or
  `Administrators`, which owns what an elevated process creates. A refusal is an
  error, never taken for no server. Any other path is the caller's choice, as
  `server-access` needs, except that on Windows a pipe the client's user owns is
  taken only from a process of that user.
- On Windows a plain client cannot inspect the process of an elevated server
  started in another logon session (over SSH, say). It takes such a server only
  where the pipe grants nothing to anyone but that user and `SYSTEM`, so with
  `socket-access = "users"` it is refused.
- A Windows pipe name does not mark where the user ends and the label begins, so
  a user `a` cannot attach to the label pipes of a user `a-b` (`tmxr-a-…`): the
  client takes them for its own. That server serves such a guest on a `-S` pipe
  with another name.
- On Linux, `nobody` (the overflow uid) in a user namespace that does not map
  every user is refused at its own label sockets, as that uid stands for any
  user the namespace cannot name: it needs a `-S` path outside `tmxr-<uid>`.
- A client runs a command the server gives it (`Detached`'s `exec`, `Lock`) only
  once the server has attached it.
- `socket-access = "users"`, read once when the server starts, opens the
  endpoint to other local users. It cannot change later: `interprocess` creates
  each pipe instance from the listener's options, without `WRITE_DAC`.
- Every accepted connection is identified by the user its process runs as and
  admitted only when that is the owner, root or SYSTEM, or a user
  `server-access` names. A `server-access -r` user's clients, and an `attach -r`
  client, are read-only.

## Read-only clients

A read-only client's commands, keys, pastes and mouse start no process, write to
no pane or popup and change no other client, and no session's current window,
directory or environment.

- It runs only the commands in `cmds::access::READ_ONLY`, and of those none that
  by its flags or its target would do more. `show-environment` is not in that
  list.
- Its environment never names the desktop a copy goes to. The copy goes by the
  client that can write which was last typed in, or by the server's own
  environment when there is none.
- The formats of a command it runs start no jobs: `#(…)` shows nothing. The
  owner's formats (status line, titles, hooks) run theirs as for any client.
- A command list takes its authority (`rights::Authority`) as it starts and
  keeps it across waits, whether or not the client stays connected. A client
  made read-only while it is still connected makes its waiting lists read-only.
- The limits of `attach -r` start once the client is attached: the command that
  attaches it has a writer's rights (environment, `-c`, a window target), as in
  tmux.
- The message log holds nothing that its commands or its own input cause, and
  its keys do not count toward `assume-paste-time`. The log goes by who caused a
  message, not by who is shown it: the owner's message to a read-only client,
  the error of a writer's list whose client has gone, and the server's own
  alerts are logged. An alert adds one line however many clients see it or
  sessions hold its window; sessions that word it differently add one each.
- `server-access` is asked again as the server takes a connection.
- A hook's commands are the owner's and are not restricted, whoever's event
  fired it.
- A `TERM` or tty name holding other characters than terminals' names do is
  taken as not given.

What a read-only client still does:

- Its terminal's focus, colour and theme reports reach pane programs.
- Its size counts toward window sizes unless it has `ignore-size`.
- Attaching or switching makes that session the most recently used, which a
  command without `-t` from a shell outside tmxr then picks, as in tmux.
- `switch-client -r` lifts what `attach -r` set. It does not lift
  `server-access -r`.
- `detach-client -E` and `-P` on itself run in its own process, as its own user.

## Framing and messages

Each message is a little-endian `u32` length and a `postcard` body; a frame past
`MAX_FRAME` closes the connection, and nothing is allocated from a length past
it. Standard input and command output go in pieces (`STDIN_PIECE`).

A connection starts with a `Hello` each way, then the client sends one
`Command`. An attaching command turns the connection into an attached client;
any other gets one `CommandResult` and the connection closes.

- A client's `Stdin` pieces are joined up to `STDIN_MAX_BYTES` in all. Past that
  the server keeps none of it and answers the `Command` with an error, without
  running it. Input that passes the limit after the `Command`, while its list
  waits, fails the command that reads it.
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
