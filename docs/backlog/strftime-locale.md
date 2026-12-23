# Format `%c` and `%x` by the locale, as tmux does

2026-11-02

`format::strftime` covers the C locale. With `LANG=en_US.UTF-8`, tmux formats
`%c` and `%x` by the locale (`Wed 15 Nov 2023 06:13:20 AM PST`, `11/02/2026`),
tmxr as C (`Wed Nov 15 06:13:20 2023`, `11/02/26`); `formats.toml`'s date cases
differ against a locally built tmux. CI's oracle passes on the runner's locale:
it pins `LC_ALL` for the attach client only, and its servers and command clients
inherit the caller's. `%Z` is kept as written, `LocalTime` having no zone name.

- (a) Keep the C locale.
- (b) Follow the locale, through libc on Unix and its own answer on Windows.

Recommendation: (a), so formats read the same on every platform.
