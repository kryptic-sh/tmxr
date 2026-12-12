# 21 — ASCII and colour

Asked for by the owner (2026-12-12): tmxr should work on a machine with no
proper colour support and no Unicode font, such as a raw Linux VT, a serial
console, `TERM=dumb` or a terminal under `NO_COLOR`. Every client is decided for
on its own, from the environment its hello carries, since one server serves a
desktop terminal and a console at once. Everything a client sees (panes,
borders, status line, menus, picker, popups) passes through `AnsiBackend::draw`
in `crates/tmxr-server/src/backend.rs`, so both slices work there, at encode
time, and nothing that draws needs to know.

## Slice 1 — colour

- `ColourDepth::None`: no colour of any kind (foreground, background, underline
  colour); modifiers are kept. As tmux draws on a terminal without `setab` (tmux
  3.8a on `TERM=vt100`, checked 2026-12-12): a cell on a background other than
  the default or black is reversed, so the status line, selections and menus
  stay visible; a reversed cell whose foreground is other than the default or
  white is drawn plain; a bright foreground is bold. Black, white and bright are
  read by colour number, so the 256's first 16 count as the SGR colours do,
  where tmux tells them apart (the backlog's `rgb-colour auto` entry).
- `rgb-colour` takes `on`, `off` (the 256), `16`, `none` and `auto`, and
  defaults to `auto` (the owner's call). An explicit value wins over the
  environment, `NO_COLOR` included.
- `auto`, first match winning (`ColourDepth::resolve`, a pure function over an
  environment lookup; `TERM` and `COLORTERM` case-insensitively, `TERM_PROGRAM`
  exactly):
  1. `NO_COLOR` set and not empty → none.
  2. `TERM` of `dumb`, or a DEC VT (`vt<digits>[-suffix]`, such as `vt100` or
     `vt100-am`; a name containing `color` is never one) → none.
  3. 24-bit colour advertised → 24-bit: `COLORTERM` of `truecolor` or `24bit`, a
     non-empty `WT_SESSION`, a `TERM` containing `-direct`, `truecolor`,
     `24bit`, kitty, alacritty, wezterm, ghostty or foot, or a `TERM_PROGRAM` of
     exactly `iTerm.app`, `WezTerm`, `ghostty` or `vscode`.
  4. `TERM=linux` (the Linux console, which takes SGR 30–37, 40–47, 90–97) →
     the 16.
  5. A `TERM` containing `256col`, or no `TERM` (Windows' console) → the 256.
  6. Anything else → the 16.

The client forwards its whole environment (`tmxr_term::env::vars`), so the
server sees every variable above.

## Slice 2 — glyphs

Waits for a shared kryptic-sh crate for glyph and colour downgrading, which hjkl
is coordinating: `capr` (kryptic-sh/capr). The crate provides a width-preserving
`sanitize_symbol(&str, Glyphs) -> Cow<str>` and the shared `auto` rule; tmxr's
slice 2 calls them rather than keeping its own copy.

- A `glyphs` option, `auto`, `unicode` or `ascii`, resolved per client like
  `rgb-colour`. `auto`: a `TERM` of `dumb`, `linux` or a DEC VT (the same
  `vt<digits>[-suffix]` rule as the colour one, one helper for both) → ascii;
  else the locale's codeset, the first non-empty of `LC_ALL`, `LC_CTYPE`,
  `LANG`: a codeset of `utf8` / `utf-8` after a dot, or a bare value that is one
  (`LC_CTYPE=UTF-8`, as macOS's Terminal sends over SSH), case-insensitively →
  unicode; any other codeset, or `C` / `POSIX` → ascii; no locale at all →
  unicode.
- An encode-time pass in `AnsiBackend::draw`, through `sanitize_symbol`: every
  non-ASCII cell symbol becomes ASCII (box drawing → `|`, `-`, `+`; arrows; `·`;
  blocks → `#`; anything else `?`), padded to the cell's width so no column
  shifts.
- Considered and left for the backlog: DEC line drawing (ACS), which a VT100
  draws as real lines but which needs the charset switched around each run.

The colour resolver (`ColourDepth::resolve`) may move into the same crate later,
once it exists, so every kryptic-sh tool detects colour alike; its rules above
already match the ones agreed for it.
