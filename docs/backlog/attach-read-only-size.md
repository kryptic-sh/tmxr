# Leave a read-only attach's size out, as tmux does

2027-01-02

In tmux `attach-session -r` is an alias for `-f read-only,ignore-size` (3.8a man
page), and tmxr's `switch-client -r` sets both too. tmxr's `attach -r` sets only
`read-only` (`attach_to`), so the client's size still counts toward window
sizes.

Options: (a) follow tmux; (b) keep it. Recommendation: (a). It matches tmux,
gives `-r` one meaning in `attach-session` and `switch-client`, and keeps a
client that can only look from sizing windows while another client's size counts
(when all have `ignore-size`, as one alone does, its size is still used:
`window_client_size`). `attach -f read-only` would still give a read-only client
whose size counts. (a) also changes what
[read-only clients](../protocol.md#read-only-clients) says of its size, and the
read-only entry in [differences from tmux](../tmux-differences.md).
