# A client with no controlling terminal never sees a resize

2026-11-10

`SIGWINCH` goes to the foreground group of the terminal's session, and a pty
that is no session's controlling terminal (a client under a `setsid` launcher)
has none, so ttyr never reports `Event::Resize`: the client keeps the size it
attached with. A possible fix is polling `Reader::size` on a timer. Found by
reading.
