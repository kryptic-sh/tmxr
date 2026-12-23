# A long OSC 52 copy is lost with `set-clipboard on`

2026-12-24

A program's OSC 52 copy of more than 765 bytes is dropped without a word. vt1k's
`vte` is built without its `std` feature, so it keeps 1024 bytes of an OSC
(`MAX_OSC_RAW`), drops the rest and still dispatches. With `52;c;DATA` it keeps
1021 base64 characters, not a multiple of 4, and `Server::program_clipboard`'s
`util::base64_decode` rejects them. An empty selection (`52;;`) is lost the same
way; a two-character one is cut to 765 bytes without a word. Found by reading
`server/mod.rs`, `util.rs`, vt1k 0.2.2's `parser.rs` and vte 0.15.0; not run.
The same limit cuts every OSC, so a long title is cut and a long OSC 8 address
becomes a wrong link.

Fix: take OSC 52 out of the stream before vt1k, as `modes::ModeSplitter` takes
the colour OSCs. vt1k has the same limit on its own list and may raise it.
