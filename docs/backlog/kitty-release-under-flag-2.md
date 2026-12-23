# Keep kitty's text-key release under flag 2, or the spec's

2026-11-10

The kitty protocol's spec says a key that types text has no event types without
flag 8; kitty's own encoder still reports its release (`CSI 97;1:3u`) under flag
2, and `tmxr-term`'s `encode::kitty` does as kitty does, so a game under flags 1
and 2 does not see `w` stuck down. kitty's Escape release under flag 2 alone,
sent as a second Escape, is not copied: tmxr sends nothing. Decided while
building; the owner may prefer the spec.

- (a) Keep kitty's behaviour.
- (b) Follow the spec and send no release.

Recommendation: (a), so no program sees a key stuck down.
