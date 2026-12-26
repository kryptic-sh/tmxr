//! A ratatui backend that renders into a byte buffer instead of a terminal.
//!
//! Each attached client gets a `ratatui::Terminal<AnsiBackend>` sized like
//! the client's terminal; ratatui's double buffering then produces only the
//! cells that changed, which this backend encodes as ANSI escapes for the
//! client to write out. Escapes are generated here directly rather than
//! through crossterm's `queue!`, because on Windows crossterm falls back to
//! console API calls when it cannot confirm ANSI support for the process's
//! own console — and the server, detached, has none.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::rc::Rc;

use capr::{
    Glyphs,
    nearest_16,
    nearest_256,
    sanitize_symbol,
};
use ratatui::backend::{
    Backend,
    ClearType,
    WindowSize,
};
use ratatui::buffer::Cell;
use ratatui::layout::{
    Position,
    Size,
};
use ratatui::style::{
    Color,
    Modifier,
};

use crate::copy::Underline;

pub struct AnsiBackend {
    out: String,
    size: Size,
    cursor: Position,
    /// The colours the terminal takes; colours beyond them are sent as their
    /// nearest it has.
    depth: ColourDepth,
    /// The glyphs the terminal can draw; a symbol beyond them is sent as
    /// ASCII of the same width.
    glyphs: Glyphs,
    /// The hyperlinks the renderer put in cells, shared with it.
    links: Rc<RefCell<Links>>,
    /// The terminal draws underline styles and colours (tmux's `usstyle`);
    /// without, any underline is sent as a plain one.
    underline_styles: bool,
}

/// Largest 24-bit carrier ID representable in `Color::Rgb` (IDs start at 1).
const MAX_LINK_ID: u32 = 0x00ff_ffff;

/// What a client is sent beside a cell's style, each distinct one numbered
/// with a 24-bit ID: its OSC 8 hyperlink and how it is underlined beyond a
/// plain underline. A cell carries the number in ratatui's
/// `underline_color`, which nothing else uses: so the frame diff redraws a
/// cell whose decoration changed, and [`AnsiBackend`] writes it as OSC 8 and
/// SGR, never as that colour.
///
/// Entries not used in the latest completed frame are pruned by
/// [`Links::prune`] after ratatui swaps its buffers, while monotonically
/// advancing IDs ensure a newly added decoration never collides with one
/// still in the previous frame's buffer.
#[derive(Debug, Default)]
pub struct Links {
    by_id: HashMap<u32, LinkEntry>,
    by_dec: HashMap<Decoration, u32>,
    next_id: u32,
    frame: u64,
    used_this_frame: usize,
}

#[derive(Debug)]
struct LinkEntry {
    decoration: Decoration,
    last_frame: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Decoration {
    /// The link as OSC 8 writes it: its parameters (`id=…`) and URI.
    link: Option<(String, String)>,
    underline: Underline,
}

impl Links {
    /// Mark the start of a new frame before cells are populated with
    /// [`Links::carrier`].
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.used_this_frame = 0;
    }

    /// Drop decorations that were not used in the frame that just finished
    /// drawing (and therefore no longer appear in ratatui's previous buffer).
    pub fn prune(&mut self) {
        if self.used_this_frame < self.by_id.len() {
            let frame = self.frame;
            self.by_id.retain(|_, entry| {
                if entry.last_frame == frame {
                    true
                } else {
                    self.by_dec.remove(&entry.decoration);
                    false
                }
            });
        }
    }

    /// The `underline_color` that carries `link` and `underline`; the
    /// default colour, carrying nothing, for neither.
    pub fn carrier(&mut self, link: Option<&vt1k::Hyperlink>, underline: Underline) -> Color {
        let underline = if underline.is_plain() {
            Underline::NONE
        } else {
            underline
        };
        if link.is_none() && underline == Underline::NONE {
            return Color::Reset;
        }
        let link = link.map(|link| {
            let params = link
                .id
                .as_ref()
                .map_or_else(String::new, |id| format!("id={id}"));
            (params, link.uri.clone())
        });
        let entry = Decoration { link, underline };
        let id = if let Some(&id) = self.by_dec.get(&entry) {
            if let Some(slot) = self.by_id.get_mut(&id)
                && slot.last_frame != self.frame
            {
                slot.last_frame = self.frame;
                self.used_this_frame += 1;
            }
            id
        } else {
            let Some(id) = self.alloc_id() else {
                return Color::Reset;
            };
            self.by_dec.insert(entry.clone(), id);
            self.by_id.insert(
                id,
                LinkEntry {
                    decoration: entry,
                    last_frame: self.frame,
                },
            );
            self.used_this_frame += 1;
            id
        };
        let [_, r, g, b] = id.to_be_bytes();
        Color::Rgb(r, g, b)
    }

    fn alloc_id(&mut self) -> Option<u32> {
        if self.by_id.len() >= MAX_LINK_ID as usize {
            return None;
        }
        loop {
            self.next_id = if self.next_id >= MAX_LINK_ID {
                1
            } else {
                self.next_id + 1
            };
            if !self.by_id.contains_key(&self.next_id) {
                return Some(self.next_id);
            }
        }
    }

    /// What a cell's `underline_color` carries, if anything.
    fn of(&self, c: Color) -> Option<&Decoration> {
        let Color::Rgb(r, g, b) = c else {
            return None;
        };
        let n = u32::from_be_bytes([0, r, g, b]);
        self.by_id.get(&n).map(|e| &e.decoration)
    }
}

/// How many colours a client's terminal takes (`rgb-colour`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourDepth {
    /// 24-bit colour.
    TrueColour,
    /// The xterm 256.
    Colours256,
    /// The 16 ANSI colours.
    Colours16,
    /// No colour at all, as for a terminal without `setab`: each cell keeps
    /// its modifiers, which stand in for its colours as [`colourless`] says.
    None,
}

impl ColourDepth {
    /// The depth `rgb-colour` set to `setting` gives a client whose
    /// environment `env` reads. An explicit value is taken as it is, even
    /// over `NO_COLOR`: who asked for colour gets it. `auto` is capr's
    /// rule (`capr::ColorMode::Auto`), shared with the other kryptic-sh
    /// tools so they all detect colour alike; it decides from the
    /// environment alone, not terminfo as tmux does.
    pub fn resolve<'a>(setting: &str, env: impl Fn(&str) -> Option<&'a str>) -> Self {
        use capr::{
            ColorDepth,
            ColorMode,
        };
        let mode = match setting {
            "off" => ColorMode::Ansi256,
            "16" => ColorMode::Ansi16,
            "none" => ColorMode::Never,
            "auto" => ColorMode::Auto,
            _ => ColorMode::Always,
        };
        match mode.resolve_with(|k| env(k).map(OsString::from)) {
            ColorDepth::TrueColor => Self::TrueColour,
            ColorDepth::Ansi256 => Self::Colours256,
            ColorDepth::Ansi16 => Self::Colours16,
            ColorDepth::None => Self::None,
        }
    }
}

/// The variation selector that makes the symbol before it an emoji, which
/// terminals disagree on drawing one cell wide or two.
const VS16: char = '\u{fe0f}';

/// The `glyphs` setting `value` names: capr's own spellings, case ignored,
/// so the config file and `set-option` agree.
pub fn glyph_mode(value: &str) -> Result<capr::GlyphMode, String> {
    value.parse().map_err(|e: capr::ParseModeError| {
        format!("glyphs: unknown value: {value} ({})", e.expected())
    })
}

impl AnsiBackend {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            out: String::new(),
            size: Size::new(cols, rows),
            cursor: Position::new(0, 0),
            depth: ColourDepth::TrueColour,
            glyphs: Glyphs::Unicode,
            underline_styles: false,
            links: Rc::default(),
        }
    }

    /// The hyperlink table, for the renderer to fill as it draws.
    pub fn links(&self) -> Rc<RefCell<Links>> {
        Rc::clone(&self.links)
    }

    /// The colours to send (`rgb-colour`).
    /// Send underline styles and colours, for a terminal that takes them.
    pub fn set_underline_styles(&mut self, on: bool) {
        self.underline_styles = on;
    }

    pub fn set_depth(&mut self, depth: ColourDepth) {
        self.depth = depth;
    }

    pub const fn depth(&self) -> ColourDepth {
        self.depth
    }

    /// The glyphs to send (`glyphs`).
    pub fn set_glyphs(&mut self, glyphs: Glyphs) {
        self.glyphs = glyphs;
    }

    /// `text` as this terminal can draw it, for what goes out beside the
    /// cells (the window title): each character on its own, since text
    /// here is not split into cells.
    pub fn plain<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if !self.glyphs.is_ascii() || text.is_ascii() {
            return Cow::Borrowed(text);
        }
        let mut buf = [0; 4];
        Cow::Owned(
            text.chars()
                .map(|c| sanitize_symbol(c.encode_utf8(&mut buf), self.glyphs, &[]).into_owned())
                .collect(),
        )
    }

    pub fn set_size(&mut self, cols: u16, rows: u16) {
        self.size = Size::new(cols, rows);
    }

    /// Bytes produced since the last call.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out).into_bytes()
    }

    /// Append raw bytes (mode switches, OSC sequences) to the next output.
    pub fn push_raw(&mut self, s: &str) {
        self.out.push_str(s);
    }
}

/// ANSI colour `n` (0 to 15) as ratatui names it.
fn ansi_colour(n: u8) -> Color {
    const NAMED: [Color; 16] = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    NAMED[usize::from(n & 15)]
}

/// The modifiers `m` of a cell coloured `fg` on `bg` become to stand in for
/// its colours on a terminal without any, as tmux's `tty_attributes` does
/// for one without `setab`: a cell on a background other than the default
/// or black is reversed, so a status line, selection or menu still stands
/// out; a reversed cell whose foreground, its background once reversed, is
/// other than the default or white is not, as tmux takes it for one an
/// application reversed to colour it; and a bright foreground is bold.
///
/// Black, white and the bright ones are read by their ANSI number
/// ([`ansi_number`]). tmux compares the colours as sent, and only SGR 40,
/// 37 and 90 to 97 count there; a cell here holds SGR 40 and `48;5;0` (or a
/// style's `bg=black` and `bg=colour0`) alike, so the 256's first 16 count
/// as the SGR colours do, where tmux reverses a `48;5;0` background, keeps
/// a reversed `38;5;7` foreground plain and leaves `38;5;8` to `38;5;15`
/// unbolded.
fn colourless(mut m: Modifier, fg: Color, bg: Color) -> Modifier {
    const BLACK: u8 = 0;
    const WHITE: u8 = 7;
    const BRIGHT: std::ops::RangeInclusive<u8> = 8..=15;
    if m.contains(Modifier::REVERSED) {
        if fg != Color::Reset && ansi_number(fg) != Some(WHITE) {
            m.remove(Modifier::REVERSED);
        }
    } else if bg != Color::Reset && ansi_number(bg) != Some(BLACK) {
        m.insert(Modifier::REVERSED);
    }
    if ansi_number(fg).is_some_and(|n| BRIGHT.contains(&n)) {
        m.insert(Modifier::BOLD);
    }
    m
}

/// The ANSI colour (0 to 15) `c` is, whether numbered among the 256 (as
/// every cell from a pane or a style holds it) or named; none for the
/// default, the rest of the 256 and RGB.
fn ansi_number(c: Color) -> Option<u8> {
    match c {
        Color::Indexed(n) if n < 16 => Some(n),
        Color::Indexed(_) | Color::Rgb(..) | Color::Reset => None,
        named => (0..16).find(|&n| ansi_colour(n) == named),
    }
}

fn sgr_colour(out: &mut String, c: Color, fg: bool, depth: ColourDepth) {
    if depth == ColourDepth::None {
        return;
    }
    let base = if fg { 30 } else { 40 };
    let c = match c {
        Color::Rgb(r, g, b) if depth != ColourDepth::TrueColour => {
            Color::Indexed(nearest_256(r, g, b))
        }
        c => c,
    };
    let c = match c {
        Color::Indexed(i) if depth == ColourDepth::Colours16 => ansi_colour(nearest_16(i)),
        c => c,
    };
    let _ = match c {
        Color::Reset => Ok(()),
        Color::Black => write!(out, ";{}", base),
        Color::Red => write!(out, ";{}", base + 1),
        Color::Green => write!(out, ";{}", base + 2),
        Color::Yellow => write!(out, ";{}", base + 3),
        Color::Blue => write!(out, ";{}", base + 4),
        Color::Magenta => write!(out, ";{}", base + 5),
        Color::Cyan => write!(out, ";{}", base + 6),
        Color::Gray => write!(out, ";{}", base + 7),
        Color::DarkGray => write!(out, ";{}", base + 60),
        Color::LightRed => write!(out, ";{}", base + 61),
        Color::LightGreen => write!(out, ";{}", base + 62),
        Color::LightYellow => write!(out, ";{}", base + 63),
        Color::LightBlue => write!(out, ";{}", base + 64),
        Color::LightMagenta => write!(out, ";{}", base + 65),
        Color::LightCyan => write!(out, ";{}", base + 66),
        Color::White => write!(out, ";{}", base + 67),
        Color::Indexed(i) => write!(out, ";{};5;{i}", base + 8),
        Color::Rgb(r, g, b) => write!(out, ";{};2;{r};{g};{b}", base + 8),
    };
}

/// The bytes that draw `text`, a format's styled runs, from the cursor in
/// at most `cols` cells: each cell's SGR, from a reset, then its character.
pub(crate) fn styled_bytes(text: &str, cols: u16) -> Vec<u8> {
    let mut line = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, cols, 1));
    let end = crate::render::draw_runs(
        &mut line,
        0,
        0,
        cols,
        ratatui::style::Style::default(),
        text,
    );
    let mut out = String::new();
    let mut x = 0;
    while x < end {
        let Some(cell) = line.cell((x, 0)) else {
            break;
        };
        out.push_str(&sgr(cell, ColourDepth::TrueColour, Underline::NONE));
        out.push_str(cell.symbol());
        // A wide character covers the cells after it.
        x += (ratatui::text::Line::raw(cell.symbol()).width() as u16).max(1);
    }
    out.into_bytes()
}

/// A full SGR sequence (starting from a reset) for one cell's style, its
/// underline's style and colour as `underline` says (sent only to a
/// terminal that takes them).
fn sgr(cell: &Cell, depth: ColourDepth, underline: Underline) -> String {
    let mut s = String::from("\x1b[0");
    let m = if depth == ColourDepth::None {
        colourless(cell.modifier, cell.fg, cell.bg)
    } else {
        cell.modifier
    };
    for (flag, code) in [
        (Modifier::BOLD, 1),
        (Modifier::DIM, 2),
        (Modifier::ITALIC, 3),
        (Modifier::UNDERLINED, 4),
        (Modifier::SLOW_BLINK, 5),
        (Modifier::RAPID_BLINK, 6),
        (Modifier::REVERSED, 7),
        (Modifier::HIDDEN, 8),
        (Modifier::CROSSED_OUT, 9),
    ] {
        if m.contains(flag) {
            let _ = write!(s, ";{code}");
            // Another style than a single line, as tmux's Smulx: 4:n.
            if flag == Modifier::UNDERLINED && !underline.is_plain() {
                let n = underline.style.sgr();
                if n > 1 {
                    let _ = write!(s, ":{n}");
                }
            }
        }
    }
    sgr_colour(&mut s, cell.fg, true, depth);
    sgr_colour(&mut s, cell.bg, false, depth);
    if m.contains(Modifier::UNDERLINED) {
        underline_colour(&mut s, underline.colour, depth);
    }
    s.push('m');
    s
}

/// An underline colour's parameters, as tmux's Setulc / Setulc1 send them:
/// `58:2:r:g:b`, or `58:5:n` for a terminal without 24-bit colour.
fn underline_colour(out: &mut String, c: vt1k::Color, depth: ColourDepth) {
    let index = match c {
        _ if depth == ColourDepth::None => return,
        vt1k::Color::Default => return,
        vt1k::Color::Rgb(r, g, b) if depth == ColourDepth::TrueColour => {
            let _ = write!(out, ";58:2:{r}:{g}:{b}");
            return;
        }
        vt1k::Color::Rgb(r, g, b) => nearest_256(r, g, b),
        vt1k::Color::Idx(i) => i,
    };
    let index = if depth == ColourDepth::Colours16 {
        nearest_16(index)
    } else {
        index
    };
    let _ = write!(out, ";58:5:{index}");
}

impl Backend for AnsiBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let links = Rc::clone(&self.links);
        let links = links.borrow();
        // Where the client's cursor is after the last cell, known only when
        // what was written is ASCII, each byte a column. After anything else
        // the terminal's own width table decides how far it moved, which may
        // not be unicode-width's, so the next cell is always placed.
        let mut cursor: Option<Position> = None;
        // The row and column where the last symbol ends, over which cells
        // ratatui still emits (the one after a VS16 emoji, which a terminal
        // that draws it two wide would erase it by writing into) are skipped.
        let mut covered: (u16, u16) = (0, 0);
        let mut style: Option<String> = None;
        let mut link: Option<&(String, String)> = None;
        for (x, y, cell) in content {
            if y == covered.0 && x < covered.1 {
                continue;
            }
            if cursor != Some(Position::new(x, y)) {
                let _ = write!(self.out, "\x1b[{};{}H", y + 1, x + 1);
            }
            let decoration = links.of(cell.underline_color);
            let underline = decoration
                .map(|d| d.underline)
                .filter(|_| self.underline_styles)
                .unwrap_or(Underline::NONE);
            let want = sgr(cell, self.depth, underline);
            if style.as_deref() != Some(want.as_str()) {
                self.out.push_str(&want);
                style = Some(want);
            }
            let cell_link = decoration.and_then(|d| d.link.as_ref());
            if cell_link != link {
                let (params, uri) = cell_link.map_or(("", ""), |(p, u)| (p.as_str(), u.as_str()));
                let _ = write!(self.out, "\x1b]8;{params};{uri}\x1b\\");
                link = cell_link;
            }
            // A zero-width symbol is "" in ASCII, which leaves the terminal's
            // cursor behind the cell it is drawn in: a space holds the column.
            let symbol = match sanitize_symbol(cell.symbol(), self.glyphs, &[]) {
                symbol if symbol.is_empty() && !cell.symbol().is_empty() => Cow::Borrowed(" "),
                symbol => symbol,
            };
            let (end, exact) = if symbol.is_ascii() {
                (
                    x.saturating_add(u16::try_from(symbol.len()).unwrap_or(u16::MAX)),
                    true,
                )
            } else {
                let width = ratatui::text::Span::raw(symbol.as_ref()).width();
                (
                    x.saturating_add(u16::try_from(width).unwrap_or(u16::MAX)),
                    false,
                )
            };
            if symbol.contains(VS16) {
                // A terminal that draws it one cell wide leaves what was in
                // the second one: clear the width first, then draw over it.
                for _ in x..end {
                    self.out.push(' ');
                }
                let _ = write!(self.out, "\x1b[{};{}H", y + 1, x + 1);
            }
            self.out.push_str(&symbol);
            covered = (y, end);
            cursor = exact.then_some(Position::new(end, y));
        }
        if link.is_some() {
            self.out.push_str("\x1b]8;;\x1b\\");
        }
        if style.is_some() {
            self.out.push_str("\x1b[0m");
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.out.push_str("\x1b[?25l");
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.out.push_str("\x1b[?25h");
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let p = position.into();
        self.cursor = p;
        let _ = write!(self.out, "\x1b[{};{}H", p.y + 1, p.x + 1);
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.out.push_str("\x1b[0m\x1b[H\x1b[2J");
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.out.push_str(match clear_type {
            ClearType::All => "\x1b[2J",
            ClearType::AfterCursor => "\x1b[J",
            ClearType::BeforeCursor => "\x1b[1J",
            ClearType::CurrentLine => "\x1b[2K",
            ClearType::UntilNewLine => "\x1b[K",
        });
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(self.size)
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.size,
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_carried_and_read_back() {
        let mut links = Links::default();
        let a = vt1k::Hyperlink {
            uri: "u".into(),
            id: None,
        };
        let b = vt1k::Hyperlink {
            uri: "u".into(),
            id: Some("k".into()),
        };
        let none = Underline::NONE;
        let (ca, cb) = (links.carrier(Some(&a), none), links.carrier(Some(&b), none));
        assert_ne!(ca, cb, "an id makes another link");
        assert_eq!(
            links.carrier(Some(&a), none),
            ca,
            "the same link, the same number"
        );
        let link = |c| links.of(c).and_then(|d| d.link.clone());
        assert_eq!(link(ca), Some((String::new(), "u".to_owned())));
        assert_eq!(link(cb), Some(("id=k".to_owned(), "u".to_owned())));
        assert_eq!(links.of(Color::Reset), None);
        // A plain underline says nothing a style does not, so is not carried.
        let single = Underline {
            style: vt1k::UnderlineStyle::Single,
            ..Underline::NONE
        };
        assert_eq!(links.carrier(None, single), Color::Reset);
    }

    #[test]
    fn links_prunes_stale_entries_and_avoids_id_collision_across_frames() {
        let mut links = Links::default();
        let link = |u: &str| vt1k::Hyperlink {
            uri: u.into(),
            id: None,
        };
        // Frame 1: A and B are on screen.
        links.begin_frame();
        let ca = links.carrier(Some(&link("https://a.example")), Underline::NONE);
        let cb = links.carrier(Some(&link("https://b.example")), Underline::NONE);
        assert_eq!(links.by_id.len(), 2);
        links.prune();
        assert_eq!(links.by_id.len(), 2);

        // Frame 2: only B remains, C appears. A is pruned after the frame.
        links.begin_frame();
        assert_eq!(
            links.carrier(Some(&link("https://b.example")), Underline::NONE),
            cb,
            "surviving link keeps its carrier ID"
        );
        let cc = links.carrier(Some(&link("https://c.example")), Underline::NONE);
        assert_ne!(
            cc, ca,
            "new link does not reuse A's ID while A is in the previous buffer"
        );
        assert_ne!(cc, cb);
        links.prune();
        assert_eq!(links.by_id.len(), 2);
        assert_eq!(links.by_dec.len(), 2);
        assert_eq!(links.of(ca), None);
        assert!(links.of(cb).is_some());
        assert!(links.of(cc).is_some());

        // Frame 3: no links at all — table empties completely.
        links.begin_frame();
        links.prune();
        assert_eq!(links.by_id.len(), 0);
        assert_eq!(links.by_dec.len(), 0);
    }

    /// A curly red underline reaches a terminal that takes underline
    /// styles as one, read back by vt1k; another gets a plain underline.
    #[test]
    fn underline_styles_and_colours_reach_a_terminal_that_takes_them() {
        let area = Rect::new(0, 0, 10, 1);
        let curly = Underline {
            style: vt1k::UnderlineStyle::Curly,
            colour: vt1k::Color::Rgb(255, 0, 0),
            ..Underline::NONE
        };
        let drawn = |styles: bool, depth: ColourDepth| -> (vt1k::UnderlineStyle, vt1k::Color) {
            let mut backend = AnsiBackend::new(10, 1);
            backend.set_underline_styles(styles);
            backend.set_depth(depth);
            let links = backend.links();
            let mut term = Terminal::with_options(
                backend,
                TerminalOptions {
                    viewport: Viewport::Fixed(area),
                },
            )
            .unwrap();
            term.draw(|f| {
                let buf = f.buffer_mut();
                buf.set_string(
                    0,
                    0,
                    "x",
                    Style::default().add_modifier(Modifier::UNDERLINED),
                );
                if let Some(cell) = buf.cell_mut((0, 0)) {
                    cell.underline_color = links.borrow_mut().carrier(None, curly);
                }
            })
            .unwrap();
            let mut vt = vt1k::Parser::new(
                std::num::NonZeroU16::MIN,
                std::num::NonZeroU16::new(10).unwrap(),
                0,
            );
            vt.process(&term.backend_mut().take());
            let cell = vt.screen().cell(0, 0).unwrap().clone();
            (cell.underline_style(), cell.underline_color())
        };
        assert_eq!(
            drawn(true, ColourDepth::TrueColour),
            (vt1k::UnderlineStyle::Curly, vt1k::Color::Rgb(255, 0, 0))
        );
        assert_eq!(
            drawn(true, ColourDepth::Colours256),
            (vt1k::UnderlineStyle::Curly, vt1k::Color::Idx(196))
        );
        assert_eq!(
            drawn(false, ColourDepth::TrueColour),
            (vt1k::UnderlineStyle::Single, vt1k::Color::Default)
        );
    }
    use ratatui::Terminal;
    use ratatui::TerminalOptions;
    use ratatui::Viewport;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn output_reproduces_the_frame_in_a_real_emulator() {
        let area = Rect::new(0, 0, 20, 3);
        let mut term = Terminal::with_options(
            AnsiBackend::new(20, 3),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.draw(|f| {
            let buf = f.buffer_mut();
            buf.set_string(0, 0, "hello", Style::default().fg(Color::Rgb(1, 2, 3)));
            buf.set_string(2, 2, "wide 漢字", Style::default().bg(Color::Indexed(200)));
        })
        .unwrap();
        let bytes = term.backend_mut().take();

        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut vt = vt1k::Parser::new(size(3), size(20), 0);
        vt.process(&bytes);
        let s = vt.screen();
        assert_eq!(s.contents_between(0, 0, 0, 20).trim_end(), "hello");
        assert_eq!(s.contents_between(2, 2, 2, 20).trim_end(), "wide 漢字");
        assert_eq!(s.cell(0, 0).unwrap().fgcolor(), vt1k::Color::Rgb(1, 2, 3));
        assert_eq!(s.cell(2, 2).unwrap().bgcolor(), vt1k::Color::Idx(200));

        // A second identical frame sends no cells at all.
        term.draw(|f| {
            let buf = f.buffer_mut();
            buf.set_string(0, 0, "hello", Style::default().fg(Color::Rgb(1, 2, 3)));
            buf.set_string(2, 2, "wide 漢字", Style::default().bg(Color::Indexed(200)));
        })
        .unwrap();
        let again = String::from_utf8(term.backend_mut().take()).unwrap();
        assert!(!again.contains("hello"), "{again:?}");
    }

    #[test]
    fn nearest_256_matches_tmux() {
        // Cube corners and exact cube colours map to themselves.
        assert_eq!(nearest_256(0, 0, 0), 16);
        assert_eq!(nearest_256(255, 255, 255), 231);
        assert_eq!(nearest_256(255, 0, 0), 196);
        assert_eq!(nearest_256(0x5f, 0x87, 0xaf), 67);
        // Mid grey is nearer a grey ramp entry than any cube colour.
        assert_eq!(nearest_256(128, 128, 128), 244);
        assert_eq!(nearest_256(8, 8, 8), 232);
        // Near black stays on the cube.
        assert_eq!(nearest_256(1, 2, 3), 16);
        // Tokyo Night's blue, #7aa2f7.
        assert_eq!(nearest_256(0x7a, 0xa2, 0xf7), 111);
    }

    #[test]
    fn rgb_off_sends_the_nearest_of_the_256() {
        let area = Rect::new(0, 0, 4, 1);
        let mut term = Terminal::with_options(
            AnsiBackend::new(4, 1),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.backend_mut().set_depth(ColourDepth::Colours256);
        term.draw(|f| {
            let style = Style::default().fg(Color::Rgb(255, 0, 0));
            f.buffer_mut().set_string(0, 0, "x", style);
        })
        .unwrap();
        let out = String::from_utf8(term.backend_mut().take()).unwrap();
        assert!(out.contains(";38;5;196"), "{out:?}");
        assert!(!out.contains(";38;2;"), "{out:?}");
    }

    #[test]
    fn sixteen_colours_send_the_nearest_ansi_colour() {
        // Pure red, blue, green, yellow and white, the darkest and
        // lightest greys, and the first 16 as themselves.
        for (c, want) in [(196, 9), (21, 12), (46, 10), (226, 11), (231, 15)] {
            assert_eq!(nearest_16(c), want, "colour {c}");
        }
        assert_eq!((nearest_16(232), nearest_16(255)), (0, 15));
        assert!((0..16).all(|c| nearest_16(c) == c));

        let area = Rect::new(0, 0, 4, 1);
        let mut term = Terminal::with_options(
            AnsiBackend::new(4, 1),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.backend_mut().set_depth(ColourDepth::Colours16);
        term.draw(|f| {
            let style = Style::default()
                .fg(Color::Rgb(255, 0, 0))
                .bg(Color::Indexed(21));
            f.buffer_mut().set_string(0, 0, "x", style);
        })
        .unwrap();
        let out = String::from_utf8(term.backend_mut().take()).unwrap();
        assert!(out.contains(";91;104"), "{out:?}");
        assert!(!out.contains(";38;") && !out.contains(";48;"), "{out:?}");
    }

    /// A frame of box drawing, a wide CJK character, an arrow and a mark
    /// with `end` after each, drawn for a terminal with `glyphs`.
    fn drawn_glyphs(glyphs: Glyphs) -> Vec<u8> {
        let area = Rect::new(0, 0, 30, 2);
        let mut term = Terminal::with_options(
            AnsiBackend::new(30, 2),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.backend_mut().set_glyphs(glyphs);
        term.draw(|f| {
            let buf = f.buffer_mut();
            buf.set_string(0, 0, "┌──┐", Style::default());
            buf.set_string(0, 1, "└──┘", Style::default());
            buf.set_string(5, 0, "日end", Style::default());
            buf.set_string(10, 0, "→end", Style::default());
            buf.set_string(15, 0, "🔑end", Style::default());
            buf.set_string(20, 0, "e\u{301}end", Style::default());
        })
        .unwrap();
        term.backend_mut().take()
    }

    /// The screen the bytes draw, read back by vt1k.
    fn screen_of(bytes: &[u8]) -> vt1k::Parser {
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut vt = vt1k::Parser::new(size(2), size(30), 0);
        vt.process(bytes);
        vt
    }

    /// An ASCII client gets no byte beyond ASCII, each glyph as one of its
    /// own width so the cells after a wide one stay in their columns; a
    /// Unicode client gets the glyphs.
    #[test]
    fn an_ascii_client_gets_ascii_of_the_same_width() {
        let ascii = drawn_glyphs(Glyphs::Ascii);
        assert!(ascii.is_ascii(), "{:?}", String::from_utf8_lossy(&ascii));
        let vt = screen_of(&ascii);
        let row = |vt: &vt1k::Parser, row| vt.screen().contents_between(row, 0, row, 30);
        assert_eq!(
            row(&vt, 0).trim_end(),
            "+--+ ??end>end * endeend",
            "{:?}",
            row(&vt, 0)
        );
        assert_eq!(row(&vt, 1).trim_end(), "+--+");

        let unicode = drawn_glyphs(Glyphs::Unicode);
        let unicode_vt = screen_of(&unicode);
        assert_eq!(
            row(&unicode_vt, 0).trim_end(),
            "┌──┐ 日end→end 🔑ende\u{301}end"
        );
        // Each `end` starts in the same column as it does in ASCII.
        for col in [7, 11, 17, 21] {
            for vt in [&vt, &unicode_vt] {
                assert_eq!(vt.screen().cell(0, col).unwrap().contents(), "e", "{col}");
            }
        }
    }

    /// A zero-width symbol in a cell of its own is ASCII-sanitised to
    /// nothing, which would leave the terminal's cursor a column behind
    /// the next cell: it is sent as a space.
    #[test]
    fn a_zero_width_symbol_holds_its_column_for_an_ascii_client() {
        let area = Rect::new(0, 0, 10, 1);
        let mut term = Terminal::with_options(
            AnsiBackend::new(10, 1),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.backend_mut().set_glyphs(Glyphs::Ascii);
        term.draw(|f| {
            let buf = f.buffer_mut();
            buf.set_string(0, 0, "ab", Style::default());
            buf.cell_mut((0, 0)).unwrap().set_symbol("\u{301}");
        })
        .unwrap();
        let bytes = term.backend_mut().take();
        assert!(bytes.is_ascii(), "{:?}", String::from_utf8_lossy(&bytes));
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut vt = vt1k::Parser::new(size(1), size(10), 0);
        vt.process(&bytes);
        assert_eq!(vt.screen().contents_between(0, 0, 0, 10).trim_end(), " b");
    }

    /// The bytes and the screen of drawing each of `frames` in turn on a
    /// one-row terminal `glyphs` can draw.
    fn drawn_frames(glyphs: Glyphs, frames: &[&str]) -> (Vec<u8>, vt1k::Parser) {
        let area = Rect::new(0, 0, 10, 1);
        let mut term = Terminal::with_options(
            AnsiBackend::new(10, 1),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.backend_mut().set_glyphs(glyphs);
        let mut vt = vt1k::Parser::new(
            std::num::NonZeroU16::MIN,
            std::num::NonZeroU16::new(10).unwrap(),
            0,
        );
        let mut last = Vec::new();
        for text in frames {
            term.draw(|f| f.buffer_mut().set_string(0, 0, text, Style::default()))
                .unwrap();
            last = term.backend_mut().take();
            vt.process(&last);
        }
        (last, vt)
    }

    /// A wide symbol with U+FE0F is followed by a cell of its own that
    /// ratatui sends too, when its symbol changed, though the symbol
    /// already covers it. Writing there would erase the emoji on a terminal
    /// that draws it two cells wide, and the cell after it must stay put.
    #[test]
    fn a_cell_after_a_vs16_symbol_stays_in_its_column() {
        let emoji = "\u{26a0}\u{fe0f}";
        let frames = ["abc", &format!("{emoji}d")];

        let (bytes, vt) = drawn_frames(Glyphs::Unicode, &frames);
        let row = vt.screen().contents_between(0, 0, 0, 10);
        assert_eq!(row.trim_end(), format!("{emoji}d"));
        assert_eq!(vt.screen().cell(0, 2).unwrap().contents(), "d");
        // Cleared across its width first, for a terminal that draws it one
        // cell wide, then drawn over it, and nothing written after it into
        // the cell it covers.
        let bytes = String::from_utf8(bytes).unwrap();
        assert!(bytes.contains(&format!("  \x1b[1;1H{emoji}")), "{bytes:?}");
        assert!(!bytes.contains("\x1b[1;2H"), "{bytes:?}");

        let (_, vt) = drawn_frames(Glyphs::Ascii, &frames);
        assert_eq!(vt.screen().contents_between(0, 0, 0, 10).trim_end(), "! d");
    }

    /// After a symbol the terminal may count wider or narrower than
    /// unicode-width does, the next cell is placed, so a disagreement costs
    /// one cell, not the rest of the row; after ASCII it is not, which is
    /// exact.
    #[test]
    fn a_cursor_move_follows_a_wide_symbol_only() {
        let (bytes, _) = drawn_frames(Glyphs::Unicode, &["\u{65e5}x"]);
        let bytes = String::from_utf8(bytes).unwrap();
        assert!(bytes.contains("\u{65e5}\x1b[1;3H"), "{bytes:?}");
        // One move to the row's start, none between the cells of ASCII or
        // of what ASCII mode writes in place of a wide symbol.
        for (glyphs, text) in [(Glyphs::Unicode, "abc"), (Glyphs::Ascii, "\u{65e5}x")] {
            let (bytes, _) = drawn_frames(glyphs, &[text]);
            let bytes = String::from_utf8(bytes).unwrap();
            assert_eq!(bytes.matches("\x1b[1;").count(), 1, "{bytes:?}");
        }
    }

    /// What goes out beside the cells (the window title) is sanitised too.
    #[test]
    fn plain_text_follows_the_glyphs() {
        let mut backend = AnsiBackend::new(1, 1);
        assert_eq!(backend.plain("日→x"), "日→x");
        backend.set_glyphs(Glyphs::Ascii);
        assert_eq!(backend.plain("日→x"), "??>x");
        assert_eq!(backend.plain("plain"), "plain");
    }

    /// The bytes a one-row frame of `cells` (text and style each) is sent
    /// as at `depth`.
    fn drawn_at(depth: ColourDepth, cells: &[(&str, Style)]) -> String {
        let area = Rect::new(0, 0, 40, 1);
        let mut term = Terminal::with_options(
            AnsiBackend::new(40, 1),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        term.backend_mut().set_depth(depth);
        term.draw(|f| {
            let mut x = 0;
            for (text, style) in cells {
                f.buffer_mut().set_string(x, 0, text, *style);
                x += text.len() as u16;
            }
        })
        .unwrap();
        String::from_utf8(term.backend_mut().take()).unwrap()
    }

    /// With no colour, no colour of any kind is sent, the modifiers are,
    /// and the cells stand out as tmux 3.8a draws them on a `TERM=vt100`
    /// (recorded 2026-12-12): reversed on a coloured background but black,
    /// not reversed when an application reversed a coloured foreground, and
    /// bold for a bright one. The cells are built as real ones are: from a
    /// program's output through vt1k and the copy-mode cell style, and from
    /// a tmux style through the style parser.
    #[test]
    fn no_colour_sends_modifiers_only_and_reverses_coloured_backgrounds() {
        let cell = |style: Style| {
            let mut c = Cell::default();
            c.set_style(style);
            c
        };
        let colourless = |style: Style| sgr(&cell(style), ColourDepth::None, Underline::NONE);
        let from_output = |sgr_in: &str| {
            let mut vt = vt1k::Parser::new(
                std::num::NonZeroU16::MIN,
                std::num::NonZeroU16::new(4).unwrap(),
                0,
            );
            vt.process(format!("{sgr_in}x").as_bytes());
            colourless(crate::copy::cell_style(vt.screen().cell(0, 0).unwrap()))
        };
        let (plain, reversed, bold) = ("\x1b[0m", "\x1b[0;7m", "\x1b[0;1m");
        for (output, want) in [
            ("", plain),
            ("\x1b[31m", plain),
            ("\x1b[40m", plain),
            ("\x1b[41m", reversed),
            ("\x1b[100m", reversed),
            ("\x1b[48;5;200m", reversed),
            ("\x1b[48;2;0;0;0m", reversed),
            ("\x1b[48;2;26;27;38m", reversed),
            ("\x1b[7m", reversed),
            ("\x1b[7;37m", reversed),
            ("\x1b[7;41m", reversed),
            ("\x1b[7;31m", plain),
            ("\x1b[7;31;42m", plain),
            ("\x1b[91m", bold),
            ("\x1b[7;97m", bold),
            ("\x1b[38;2;255;0;0m", plain),
            ("\x1b[3;34m", "\x1b[0;3m"),
            // Where tmux differs, comparing the colours as sent: it
            // reverses this background, and drops this reverse.
            ("\x1b[48;5;0m", plain),
            ("\x1b[7;38;5;7m", reversed),
        ] {
            assert_eq!(from_output(output), want, "{output:?}");
        }
        let from_style = |spec: &str| {
            let mut s = tmxr_command::format::Style::default();
            s.apply(spec);
            colourless(crate::render::apply(Style::default(), &s))
        };
        for (spec, want) in [
            ("bg=black", plain),
            ("bg=black,fg=yellow", plain),
            ("bg=green", reversed),
            ("bg=#1a1b26,fg=#c0caf5", reversed),
            ("fg=white,reverse", reversed),
            ("fg=red,reverse", plain),
            ("fg=brightred", bold),
        ] {
            assert_eq!(from_style(spec), want, "{spec}");
        }
        // ratatui's named colours, which nothing draws now, count alike.
        assert_eq!(colourless(Style::default().bg(Color::Black)), plain);
        assert_eq!(colourless(Style::default().fg(Color::LightRed)), bold);

        let curly_red = Underline {
            style: vt1k::UnderlineStyle::Curly,
            colour: vt1k::Color::Rgb(255, 0, 0),
            ..Underline::NONE
        };
        let underlined = cell(Style::default().add_modifier(Modifier::UNDERLINED));
        assert_eq!(
            sgr(&underlined, ColourDepth::None, curly_red),
            "\x1b[0;4:3m",
            "an underline keeps its style, not its colour"
        );

        let styled = Style::default()
            .fg(Color::Rgb(1, 2, 3))
            .bg(Color::Indexed(200));
        let out = drawn_at(
            ColourDepth::None,
            &[
                ("a", styled),
                (
                    "b",
                    Style::default()
                        .fg(Color::Indexed(21))
                        .add_modifier(Modifier::BOLD),
                ),
            ],
        );
        assert!(out.contains("\x1b[0;7ma"), "{out:?}");
        assert!(out.contains("\x1b[0;1mb"), "{out:?}");
        for colour in [";3", ";4", ";9", ";10", ";58"] {
            assert!(!out.contains(colour), "{colour} in {out:?}");
        }
        // The same frame in colour does send them, so the check above can
        // tell.
        let coloured = drawn_at(ColourDepth::Colours16, &[("a", styled)]);
        assert!(coloured.contains(";30;101"), "{coloured:?}");
    }

    /// Each `rgb-colour` value, and each rule `auto` reads, in order.
    #[test]
    fn rgb_colour_resolves_from_the_setting_then_the_environment() {
        let resolve = |setting: &str, vars: &[(&str, &str)]| {
            ColourDepth::resolve(setting, |k| {
                vars.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
            })
        };
        let auto = |vars: &[(&str, &str)]| resolve("auto", vars);
        use ColourDepth::{
            Colours16,
            Colours256,
            TrueColour,
        };

        // An explicit value is taken as it is, NO_COLOR or not.
        let hostile = [("NO_COLOR", "1"), ("TERM", "dumb")];
        for (setting, want) in [
            ("on", TrueColour),
            ("off", Colours256),
            ("16", Colours16),
            ("none", ColourDepth::None),
        ] {
            assert_eq!(resolve(setting, &hostile), want, "{setting}");
            assert_eq!(
                resolve(setting, &[("COLORTERM", "truecolor")]),
                want,
                "{setting}"
            );
        }

        // 1. NO_COLOR, set and not empty, over any sign of colour.
        let truecolour = [("COLORTERM", "truecolor"), ("TERM", "xterm-256color")];
        assert_eq!(auto(&truecolour), TrueColour);
        assert_eq!(
            auto(&[("NO_COLOR", "1"), truecolour[0], truecolour[1]]),
            ColourDepth::None
        );
        assert_eq!(auto(&[("NO_COLOR", ""), truecolour[0]]), TrueColour);

        // 2. A TERM without colour, over COLORTERM.
        for term in [
            "dumb",
            "DUMB",
            "vt52",
            "vt100",
            "vt102",
            "vt220",
            "vt320",
            "vt100-am",
            "vt220-8bit",
        ] {
            assert_eq!(
                auto(&[("TERM", term), truecolour[0]]),
                ColourDepth::None,
                "{term}"
            );
        }
        for term in ["vte-256color", "vt", "vtx", "vt100-color", "xterm-vt220"] {
            assert_ne!(auto(&[("TERM", term)]), ColourDepth::None, "{term}");
        }

        // 3. 24-bit colour, by each sign of it.
        for vars in [
            &[("COLORTERM", "truecolor")][..],
            &[("COLORTERM", "24bit")],
            &[("COLORTERM", "TrueColor")],
            &[("WT_SESSION", "{guid}")],
            &[("TERM", "xterm-direct")],
            &[("TERM", "xterm-truecolor")],
            &[("TERM", "konsole-24bit")],
            &[("TERM", "xterm-kitty")],
            &[("TERM", "alacritty")],
            &[("TERM", "wezterm")],
            &[("TERM", "xterm-ghostty")],
            &[("TERM", "foot")],
            &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "iTerm.app")],
            &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "WezTerm")],
            &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "ghostty")],
            &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "vscode")],
            &[("TERM", "xterm-direct256")],
            &[("TERM", "linux"), ("COLORTERM", "truecolor")],
        ] {
            assert_eq!(auto(vars), TrueColour, "{vars:?}");
        }
        for vars in [
            &[("TERM", "xterm-256color"), ("COLORTERM", "1")][..],
            &[("TERM", "xterm-256color"), ("WT_SESSION", "")],
            &[
                ("TERM", "xterm-256color"),
                ("TERM_PROGRAM", "Apple_Terminal"),
            ],
            &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "iterm.app")],
        ] {
            assert_eq!(auto(vars), Colours256, "{vars:?}");
        }

        // 4. The Linux console takes the 16.
        assert_eq!(auto(&[("TERM", "linux")]), Colours16);

        // 5. A TERM naming the 256, or none.
        assert_eq!(auto(&[("TERM", "xterm-256color")]), Colours256);
        assert_eq!(auto(&[("TERM", "screen-256col")]), Colours256);
        assert_eq!(auto(&[]), Colours256);
        assert_eq!(auto(&[("TERM", "")]), Colours256);

        // 6. Anything else, the 16.
        assert_eq!(auto(&[("TERM", "xterm")]), Colours16);
        assert_eq!(auto(&[("TERM", "screen")]), Colours16);
    }
}
