//! Compose one client's frame: panes, borders, status line, overlays.

use std::cell::RefCell;
use std::fmt::Write as _;

use ratatui::Terminal;
use ratatui::buffer::Buffer;
use ratatui::layout::{
    Position,
    Rect,
    Size,
};
use ratatui::style::{
    Color,
    Modifier,
    Style,
};
use ratatui::text::{
    Line,
    Span,
};
use ratatui::widgets::{
    Block,
    Borders,
    Clear,
    Paragraph,
    Widget,
};
use tmxr_command::format::{
    self,
    Colour,
};
use tmxr_config::{
    PaneIndicators,
    PaneLines,
};

use crate::backend::{
    AnsiBackend,
    Links,
};
use crate::copy::cell_style;
use crate::model::{
    ClientId,
    PaneId,
    SessionId,
    WindowId,
};
use crate::overlay::{
    Overlay,
    PickerOverlay,
    Previewed,
};
use crate::server::Server;
use crate::vars::Vars;

/// A status line as drawn: its rows' cells and click ranges, with where it
/// sat and how wide it was, so a frame drawn only for pane output repeats it.
#[derive(Debug, Clone)]
pub struct StatusCache {
    /// The session it was drawn for.
    session: SessionId,
    top: u16,
    cols: u16,
    cells: Vec<Vec<ratatui::buffer::Cell>>,
    ranges: StatusRanges,
}

/// Where the status line's ranges are, for mouse clicks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRanges {
    /// Each window, pane, session and user range: its first column, its end
    /// column and what it is.
    pub targets: Vec<(u16, u16, crate::format_draw::Range)>,
    /// Where `status-left` ends.
    pub left_end: u16,
    /// Where `status-right` starts.
    pub right_start: u16,
}

impl Default for StatusRanges {
    /// Nothing drawn (a message or prompt in the status line): every cell is
    /// outside the left, right and window parts.
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            left_end: 0,
            right_start: u16::MAX,
        }
    }
}

impl StatusRanges {
    /// What a click at `col` of the status line is on, and the window,
    /// pane, session or user range there.
    pub fn at(
        &self,
        col: u16,
    ) -> (
        tmxr_command::MouseLocation,
        Option<&crate::format_draw::Range>,
    ) {
        use tmxr_command::MouseLocation as L;
        if let Some((_, _, range)) = self.targets.iter().find(|(a, b, _)| col >= *a && col < *b) {
            (L::Status, Some(range))
        } else if col < self.left_end {
            (L::StatusLeft, None)
        } else if col >= self.right_start {
            (L::StatusRight, None)
        } else {
            (L::StatusDefault, None)
        }
    }
}

/// Resolved colours for tmux 3.8's ten theme names (`themeblack` …
/// `thememagenta`) for one client/frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ThemeColours([Colour; 10]);

impl ThemeColours {
    /// The ANSI fallback palette used when `theme` is `terminal` or when no
    /// server context is available.
    pub(crate) const fn ansi() -> Self {
        use format::ThemeColour as T;
        Self([
            T::Black.ansi_fallback(),
            T::White.ansi_fallback(),
            T::LightGrey.ansi_fallback(),
            T::DarkGrey.ansi_fallback(),
            T::Green.ansi_fallback(),
            T::Yellow.ansi_fallback(),
            T::Red.ansi_fallback(),
            T::Blue.ansi_fallback(),
            T::Cyan.ansi_fallback(),
            T::Magenta.ansi_fallback(),
        ])
    }

    /// Resolve all ten theme colours for `vars` from `srv.cfg.theme` and the
    /// `dark-theme-*` / `light-theme-*` options.
    pub(crate) fn resolve(srv: &Server, vars: &Vars<'_>) -> Self {
        use tmxr_config::Theme;
        let palette = match srv.cfg.theme {
            Theme::Terminal => return Self::ansi(),
            Theme::Light => &srv.cfg.light_theme,
            Theme::Dark => &srv.cfg.dark_theme,
            Theme::Detect => {
                let is_light = vars
                    .client
                    .and_then(|id| srv.clients.get(&id))
                    .and_then(|c| c.theme)
                    == Some(ttyr::event::ColorScheme::Light);
                if is_light {
                    &srv.cfg.light_theme
                } else {
                    &srv.cfg.dark_theme
                }
            }
        };
        let mut out = Self::ansi().0;
        for tc in format::ThemeColour::ALL {
            if let Some(spec) = palette.get(tc.option_suffix()) {
                let expanded = format::expand(spec, vars);
                if let Some(c) = format::parse_colour(&expanded)
                    && !matches!(c, Colour::Theme(_))
                {
                    out[tc.index()] = c;
                }
            }
        }
        Self(out)
    }

    /// Replace a [`Colour::Theme`] with its resolved concrete colour.
    pub(crate) fn resolve_colour(&self, c: Colour) -> Colour {
        match c {
            Colour::Theme(tc) => self.0[tc.index()],
            other => other,
        }
    }
}

fn colour(c: Colour, theme: &ThemeColours) -> Color {
    match theme.resolve_colour(c) {
        Colour::Default | Colour::Theme(_) => Color::Reset,
        Colour::Indexed(i) => Color::Indexed(i),
        Colour::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Apply a parsed tmux style on top of `base`, using ANSI fallbacks for
/// theme colours.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply(base: Style, s: &format::Style) -> Style {
    apply_themed(base, s, &ThemeColours::ansi())
}

/// Apply a parsed tmux style on top of `base`, resolving theme colours
/// against `theme`.
pub(crate) fn apply_themed(base: Style, s: &format::Style, theme: &ThemeColours) -> Style {
    let mut out = base;
    if let Some(fg) = s.fg {
        out = out.fg(colour(fg, theme));
    }
    if let Some(bg) = s.bg {
        out = out.bg(colour(bg, theme));
    }
    for (flag, m) in [
        (s.bold, Modifier::BOLD),
        (s.dim, Modifier::DIM),
        (s.italic, Modifier::ITALIC),
        (s.underscore, Modifier::UNDERLINED),
        (s.reverse, Modifier::REVERSED),
        (s.blink, Modifier::SLOW_BLINK),
        (s.hidden, Modifier::HIDDEN),
        (s.strikethrough, Modifier::CROSSED_OUT),
    ] {
        match flag {
            Some(true) => out = out.add_modifier(m),
            Some(false) => out = out.remove_modifier(m),
            None => {}
        }
    }
    out
}

/// A style option (`fg=…,bg=…`), format-expanded first.
fn style_option(spec: &str, vars: &Vars<'_>) -> Style {
    let mut s = format::Style::default();
    s.apply(&format::expand(spec, vars));
    let theme = ThemeColours::resolve(vars.srv, vars);
    apply_themed(Style::default(), &s, &theme)
}

/// Draw expanded, styled text at (`x`, `y`) without passing `max_x`.
/// Returns the column after the text.
pub(crate) fn draw_runs(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_x: u16,
    base: Style,
    text: &str,
) -> u16 {
    draw_runs_themed(buf, x, y, max_x, base, text, &ThemeColours::ansi())
}

/// [`draw_runs`] resolving `themeblack`…`thememagenta` against `theme`.
pub(crate) fn draw_runs_themed(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_x: u16,
    base: Style,
    text: &str,
    theme: &ThemeColours,
) -> u16 {
    let mut x = x;
    for (st, chunk) in format::styled(text) {
        if x >= max_x {
            break;
        }
        let style = apply_themed(base, &st, theme);
        let (nx, _) = buf.set_stringn(x, y, &chunk, usize::from(max_x - x), style);
        x = nx;
    }
    x
}

/// A menu's or popup's box over `area`, as tmux 3.6's `screen_write_box`:
/// the border drawn with `lines` in `style`, and `title` on the top border
/// from its third cell in the same style (its `#[…]` styles applied),
/// centred there for `#[align=centre]`.
pub(crate) fn draw_box_themed(
    buf: &mut Buffer,
    area: Rect,
    lines: crate::overlay::Lines,
    style: Style,
    title: &str,
    theme: &ThemeColours,
) {
    Block::default()
        .borders(Borders::ALL)
        .border_set(lines.border())
        .border_style(style)
        .render(area, buf);
    if title.is_empty() || area.width < 5 {
        return;
    }
    let (left, right) = (area.x + 2, area.x + area.width - 2);
    let centre = title.contains("align=centre") || title.contains("align=center");
    let x = if centre {
        left + (right - left).saturating_sub(runs_width(title)) / 2
    } else {
        left
    };
    draw_runs_themed(buf, x, area.y, right, style, title, theme);
}

/// Display width of expanded, styled text.
pub(crate) fn runs_width(text: &str) -> u16 {
    format::styled(text)
        .iter()
        .map(|(_, t)| Line::raw(t.as_str()).width() as u16)
        .sum()
}

/// The session client `att` shows: the session picker's highlighted one
/// while it is open (its preview), else the client's own.
fn shown(srv: &Server, att: &crate::server::Attached) -> SessionId {
    match &att.overlay {
        Some(Overlay::Picker(p)) => p
            .peeked()
            .filter(|s| srv.sessions.contains_key(s))
            .unwrap_or(att.session),
        _ => att.session,
    }
}

/// Where a client's view of its window starts, for a window larger than
/// the client (tmux 3.6's `tty_window_offset1`): a pan holds the view,
/// clamped to the window; otherwise it follows the active pane's cursor,
/// centring it once it would leave the first screenful.
pub fn window_offset(srv: &Server, att: &crate::server::Attached) -> (u16, u16) {
    window_offset_in(srv, att, att.session)
}

/// [`window_offset`] for `session`'s window, as the client shows it.
fn window_offset_in(srv: &Server, att: &crate::server::Attached, session: SessionId) -> (u16, u16) {
    let Some(win) = srv
        .sessions
        .get(&session)
        .and_then(crate::model::Session::current_window)
        .and_then(|w| srv.windows.get(&w))
    else {
        return (0, 0);
    };
    let (sx, sy) = (att.cols, att.rows.saturating_sub(srv.status_rows(session)));
    if sx >= win.cols && sy >= win.rows {
        return (0, 0);
    }
    let clamp = |o: u16, view: u16, size: u16| if view >= size { 0 } else { o.min(size - view) };
    if let Some((w, ox, oy)) = att.pan
        && w == win.id
    {
        return (clamp(ox, sx, win.cols), clamp(oy, sy, win.rows));
    }
    let Some(p) = srv.panes.get(&win.active) else {
        return (0, 0);
    };
    let shown = p.emu.shown();
    if shown.hide_cursor() {
        return (0, 0);
    }
    let (row, col) = shown.cursor_position();
    let follow = |c: u16, view: u16, size: u16| {
        if c < view {
            0
        } else if c > size.saturating_sub(view) {
            size.saturating_sub(view)
        } else {
            c - view / 2
        }
    };
    (
        follow(p.rect.x + col, sx, win.cols),
        follow(p.rect.y + row, sy, win.rows),
    )
}

/// The cursor colour client `id` shows, as RGB: what the active pane's
/// program set (OSC 12), else its `cursor-colour`, else the terminal's own,
/// as tmux's `tty_update_mode`.
pub fn cursor_colour(srv: &Server, id: ClientId) -> Option<u32> {
    let pane = srv
        .clients
        .get(&id)
        .and_then(|c| c.att.as_ref())
        .and_then(|a| srv.active_pane_of_session(shown(srv, a)))?;
    srv.panes
        .get(&pane)?
        .emu
        .shown()
        .cursor_colour()
        .or_else(|| {
            let spec = &srv.pane_options(pane).cursor_colour;
            tmxr_command::colour::rgb(spec).or_else(|| {
                let tc = format::ThemeColour::parse(spec)?;
                let vars = Vars::for_pane(srv, Some(pane), Some(id));
                match ThemeColours::resolve(srv, &vars).resolve_colour(Colour::Theme(tc)) {
                    Colour::Rgb(r, g, b) => Some(u32::from_be_bytes([0, r, g, b])),
                    Colour::Indexed(n) => Some(tmxr_command::colour::indexed(n)),
                    Colour::Default | Colour::Theme(_) => None,
                }
            })
        })
}

/// The cursor shape client `id` shows, as DECSCUSR's `Ps`: what the
/// active pane's program asked for, else its `cursor-style`, as tmux's
/// `tty_update_mode`.
pub fn cursor_style(srv: &Server, id: ClientId) -> u8 {
    let Some(pane) = srv
        .clients
        .get(&id)
        .and_then(|c| c.att.as_ref())
        .and_then(|a| srv.active_pane_of_session(shown(srv, a)))
    else {
        return 0;
    };
    match srv
        .panes
        .get(&pane)
        .map_or(0, |p| p.emu.shown().cursor_style())
    {
        0 => srv.pane_options(pane).cursor_style.ps(),
        ps => ps,
    }
}

/// Draw the client's frame. Returns the status-line window ranges.
pub fn draw(
    srv: &Server,
    id: ClientId,
    term: &mut Terminal<AnsiBackend>,
    status: Option<StatusCache>,
) -> (StatusRanges, Option<StatusCache>) {
    let mut ranges = StatusRanges::default();
    let mut drawn = None;
    let Some(att) = srv.clients.get(&id).and_then(|c| c.att.as_ref()) else {
        return (ranges, None);
    };
    let (cols, rows) = (att.cols, att.rows);
    let shown = shown(srv, att);
    let session = srv.sessions.get(&shown);
    let window = session.and_then(|s| s.current_window());
    let links = term.backend().links();
    let links = &*links;
    links.borrow_mut().begin_frame();
    let drawn_ok = term
        .draw(|f| {
            let buf = f.buffer_mut();
            let pane_rows = rows.saturating_sub(srv.status_rows(shown));
            let top = srv.window_top(shown);
            let mut cursor = None;
            if let Some(wid) = window {
                cursor = match srv.windows.get(&wid) {
                    // Larger than the client, or below a status line at the
                    // top: drawn whole, then the part in view copied out.
                    Some(win) if win.cols > cols || win.rows > pane_rows || top > 0 => {
                        let (ox, oy) = window_offset_in(srv, att, shown);
                        let (w, h) = (win.cols.max(cols), win.rows.max(pane_rows));
                        let mut whole = Buffer::empty(Rect::new(0, 0, w, h));
                        let at = draw_window(srv, id, wid, &mut whole, w, h, links);
                        for y in 0..pane_rows.min(h.saturating_sub(oy)) {
                            for x in 0..cols.min(w.saturating_sub(ox)) {
                                if let (Some(cell), Some(out)) =
                                    (whole.cell((x + ox, y + oy)), buf.cell_mut((x, y + top)))
                                {
                                    *out = cell.clone();
                                }
                            }
                        }
                        at.and_then(|c| {
                            let (x, y) = (c.x.checked_sub(ox)?, c.y.checked_sub(oy)?);
                            (x < cols && y < pane_rows).then_some(Position::new(x, y + top))
                        })
                    }
                    _ => draw_window(srv, id, wid, buf, cols, pane_rows, links),
                };
            }
            (ranges, drawn) = match status.filter(|s| still_fits(srv, att, s, cols, rows)) {
                Some(cache) => {
                    put_status(buf, &cache);
                    (cache.ranges.clone(), Some(cache))
                }
                None => {
                    let ranges = draw_status(srv, id, buf, cols, rows);
                    let cache = take_status(srv, att, buf, cols, rows, &ranges);
                    (ranges, cache)
                }
            };
            if let Some(c) = draw_overlay(srv, id, buf, cols, rows, links) {
                cursor = Some(c);
            }
            if let Some(c) = cursor {
                f.set_cursor_position(c);
            }
        })
        .is_ok();
    if drawn_ok {
        links.borrow_mut().prune();
    }
    (ranges, drawn)
}

/// Where the status line sits on a client `rows` high: its first row and how
/// many it has, none when it is off or the client is too short for it.
fn status_place(srv: &Server, att: &crate::server::Attached, rows: u16) -> Option<(u16, u16)> {
    let lines = drawn_status_rows(srv, att);
    (lines != 0 && rows > lines).then(|| (status_row(srv, att, rows), lines))
}

/// Whether `cache` still fits the status line's place and width.
fn still_fits(
    srv: &Server,
    att: &crate::server::Attached,
    cache: &StatusCache,
    cols: u16,
    rows: u16,
) -> bool {
    cache.cols == cols
        && cache.session == shown(srv, att)
        && status_place(srv, att, rows)
            .is_some_and(|(top, lines)| cache.top == top && cache.cells.len() == usize::from(lines))
}

/// The status line just drawn into `buf`, kept for frames drawn for output.
fn take_status(
    srv: &Server,
    att: &crate::server::Attached,
    buf: &Buffer,
    cols: u16,
    rows: u16,
    ranges: &StatusRanges,
) -> Option<StatusCache> {
    let (top, lines) = status_place(srv, att, rows)?;
    let cells = (top..top + lines)
        .map(|y| {
            (0..cols)
                .filter_map(|x| buf.cell((x, y)).cloned())
                .collect()
        })
        .collect();
    Some(StatusCache {
        session: shown(srv, att),
        top,
        cols,
        cells,
        ranges: ranges.clone(),
    })
}

/// Draw a kept status line back into `buf`.
fn put_status(buf: &mut Buffer, cache: &StatusCache) {
    for (dy, row) in (0u16..).zip(&cache.cells) {
        for (x, cell) in (0u16..).zip(row) {
            if let Some(out) = buf.cell_mut((x, cache.top + dy)) {
                *out = cell.clone();
            }
        }
    }
}

/// Draw panes and borders. Returns where the cursor belongs, if visible.
fn draw_window(
    srv: &Server,
    client: ClientId,
    wid: WindowId,
    buf: &mut Buffer,
    cols: u16,
    rows: u16,
    links: &RefCell<Links>,
) -> Option<Position> {
    let win = srv.windows.get(&wid)?;
    let rects = srv.pane_cells(wid);
    let vars = Vars::for_pane(srv, Some(win.active), Some(client));
    let options = srv.window_options(wid);
    let border = style_option(&options.pane_border_style, &vars);
    let active_border = style_option(&options.pane_active_border_style, &vars);
    let theme = ThemeColours::resolve(srv, &vars);
    let copy = PaneStyles {
        selection: style_option(&options.copy_mode_selection_style, &vars),
        matched: style_option(&options.copy_mode_match_style, &vars),
        current: style_option(&options.copy_mode_current_match_style, &vars),
        mark: style_option(&options.copy_mode_mark_style, &vars),
        position: style_option(&options.copy_mode_position_style, &vars),
        position_format: options.copy_mode_position_format.clone(),
        clock: style_option(&format!("fg={}", options.clock_mode_colour), &vars),
        clock_style: options.clock_mode_style,
        theme,
    };
    let w = win.cols.min(cols);
    let h = win.rows.min(rows);

    let mut cursor = None;
    for (pid, cell) in &rects {
        // The pane's own cells: its layout cell less any scrollbar.
        let r = srv.panes.get(pid).map_or(*cell, |p| p.rect);
        if let Some(c) = draw_pane(srv, *pid, r, buf, Size::new(w, h), &copy, links)
            && *pid == win.active
        {
            cursor = Some(c);
        }
        // A pane may style its own bar (`set -p pane-scrollbars-style`).
        let scrollbar = style_option(&srv.pane_options(*pid).pane_scrollbars_style, &vars);
        crate::scrollbar::draw(srv, *pid, buf, scrollbar);
    }

    // Borders: every cell of the window area that no pane covers.
    let covered = |x: u16, y: u16| {
        rects
            .iter()
            .any(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
    };
    // A window smaller than the client gets a border on its right and bottom
    // edges, as tmux's screen_redraw_cell_border, and padding beyond.
    let bw = if cols > win.cols { win.cols + 1 } else { w };
    let bh = if rows > win.rows { win.rows + 1 } else { h };
    let edge = |x: u16, y: u16| x == win.cols || y == win.rows;
    let is_border = |x: i32, y: i32| {
        x >= 0
            && y >= 0
            && x < i32::from(bw)
            && y < i32::from(bh)
            && (edge(x as u16, y as u16) || !covered(x as u16, y as u16))
    };
    let rect_of = |pane: PaneId| rects.iter().find(|(p, _)| *p == pane).map(|(_, r)| *r);
    let active = rect_of(win.active);
    // Two panes: their shared border coloured by halves (tmux's
    // screen_redraw_two_panes), with `colour` or `both` indicators.
    let halves = matches!(
        options.pane_border_indicators,
        PaneIndicators::Colour | PaneIndicators::Both
    );
    let splits = match rects.as_slice() {
        [_, (_, second)] if halves => (second.x != 0, second.y != 0),
        _ => (false, false),
    };
    let arrows = matches!(
        options.pane_border_indicators,
        PaneIndicators::Arrows | PaneIndicators::Both
    );
    // The pane a border cell belongs to, as tmux's screen_redraw_check_cell:
    // the first, from the active pane on in order, whose border it is.
    let panes = win.panes();
    let start = panes.iter().position(|p| *p == win.active).unwrap_or(0);
    let owner = |x: u16, y: u16| {
        panes[start..].iter().chain(&panes[..start]).find_map(|p| {
            rect_of(*p)
                .filter(|r| border_side(*r, x, y, splits).is_some())
                .map(|r| (*p, r))
        })
    };
    // The marked pane's border is drawn reversed, as tmux does.
    let marked = srv.marked_pane().and_then(rect_of);
    let touches = |rect: Option<hjkl_layout::LayoutRect>, x: u16, y: u16| {
        rect.is_some_and(|r| {
            let (x, y) = (i32::from(x), i32::from(y));
            let (rx, ry, rw, rh) = (
                i32::from(r.x),
                i32::from(r.y),
                i32::from(r.w),
                i32::from(r.h),
            );
            x >= rx - 1 && x <= rx + rw && y >= ry - 1 && y <= ry + rh
        })
    };
    for y in 0..bh {
        for x in 0..bw {
            if covered(x, y) {
                continue;
            }
            // The window's own edge belongs to no pane, as tmux's
            // screen_redraw_check_cell: pane-border-style, no indicators.
            let on_edge = edge(x, y);
            let (xi, yi) = (i32::from(x), i32::from(y));
            let (l, r, u, d) = (
                is_border(xi - 1, yi),
                is_border(xi + 1, yi),
                is_border(xi, yi - 1),
                is_border(xi, yi + 1),
            );
            // tmux's cell types (CELL_TOPBOTTOM …, `tmux.h`), less one.
            let cell = match (l || r, u || d) {
                (true, false) => 1,
                (false, true) | (false, false) => 0,
                (true, true) => match (l, r, u, d) {
                    (true, true, true, true) => 10,
                    (false, true, true, true) => 8,
                    (true, false, true, true) => 9,
                    (true, true, false, true) => 6,
                    (true, true, true, false) => 7,
                    (false, true, false, true) => 2,
                    (true, false, false, true) => 3,
                    (false, true, true, false) => 4,
                    _ => 5,
                },
            };
            let side = active
                .filter(|_| !on_edge)
                .and_then(|a| border_side(a, x, y, splits));
            let owned = if on_edge { None } else { owner(x, y) };
            let number;
            let mut ch = match options.pane_border_lines {
                PaneLines::Number => {
                    // Its pane's index.
                    let index = owned.and_then(|(p, _)| panes.iter().position(|q| *q == p));
                    number = index.map_or_else(
                        || "*".to_owned(),
                        |i| ((i as u32 + u32::from(options.pane_base_index)) % 10).to_string(),
                    );
                    number.as_str()
                }
                lines => border_char(lines, cell),
            };
            // An arrow one cell into the pane whose border it is, pointing
            // at the active pane, as tmux's screen_redraw_draw_borders_cell.
            if arrows
                && let Some(side) = side
                && let Some((_, owner)) = owned
            {
                let along = x == owner.x + 1
                    && (cell == 1
                        || (cell == 6 && side == Side::Bottom)
                        || (cell == 7 && side == Side::Top));
                let down = y == owner.y + 1
                    && (cell == 0
                        || (cell == 8 && side == Side::Right)
                        || (cell == 9 && side == Side::Left));
                if along || down {
                    ch = match side {
                        Side::Left => "→",
                        Side::Right => "←",
                        Side::Top => "↓",
                        Side::Bottom => "↑",
                    };
                }
            }
            let mut style = if side.is_some() && rects.len() > 1 {
                active_border
            } else {
                border
            };
            if !on_edge && touches(marked, x, y) {
                style = style.add_modifier(Modifier::REVERSED);
            }
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(ch).set_style(style);
            }
        }
    }
    // Each pane's status line on its border, as tmux's
    // screen_redraw_make_pane_status: two cells in, its width less two.
    let status = options.pane_border_status;
    if status != tmxr_config::PaneStatus::Off {
        for (pid, cell) in &rects {
            if cell.w < 4 {
                continue;
            }
            let y = match status {
                tmxr_config::PaneStatus::Top => cell.y.checked_sub(1),
                _ => Some(cell.y + cell.h),
            };
            let Some(y) = y.filter(|y| *y < h) else {
                continue;
            };
            let pvars = Vars::for_pane(srv, Some(*pid), Some(client));
            let style = if *pid == win.active {
                active_border
            } else {
                border
            };
            let format = &srv.pane_options(*pid).pane_border_format;
            let text = format::expand_time(format, &pvars);
            let x = cell.x + 2;
            let end = (cell.x + cell.w).min(w);
            if x < end {
                // Laid out as tmux's format_draw, over the border line.
                crate::format_draw::draw_at_themed(
                    buf,
                    (x, y),
                    end - x,
                    style,
                    &text,
                    false,
                    &theme,
                );
            }
        }
    }
    // Beyond a window smaller than the client (`resize-window`), as tmux.
    // `fill-character` when it is one character a cell wide, as tmux's
    // window_set_fill_character; else the border lines' outside cell.
    let fill = &options.fill_character;
    let fill_ok = fill.chars().count() == 1 && ratatui::text::Line::raw(fill.as_str()).width() == 1;
    let outside = match options.pane_border_lines {
        _ if fill_ok => fill.as_str(),
        PaneLines::Simple => ".",
        PaneLines::Spaces => " ",
        _ => "·",
    };
    for y in 0..rows {
        for x in 0..cols {
            if (x >= bw || y >= bh)
                && let Some(cell) = buf.cell_mut((x, y))
            {
                cell.set_symbol(outside).set_style(border);
            }
        }
    }
    cursor
}

/// A side of a pane's border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Which of `r`'s borders the cell (`x`, `y`) is on, as tmux's
/// screen_redraw_pane_border without pane status lines (a scrollbar is
/// inside the layout cell): with `splits` (two panes side by side, two
/// stacked), only the half of the shared border nearer the pane.
fn border_side(
    r: hjkl_layout::LayoutRect,
    x: u16,
    y: u16,
    (hsplit, vsplit): (bool, bool),
) -> Option<Side> {
    let (ex, ey) = (r.x + r.w, r.y + r.h);
    if x >= r.x && x < ex && y >= r.y && y < ey {
        return None;
    }
    if (r.y == 0 || y + 1 >= r.y) && y <= ey {
        if r.x == 0 && x == r.w && (!hsplit || y <= r.h / 2) {
            return Some(Side::Right);
        }
        if r.x != 0 {
            if x + 1 == r.x && (!hsplit || y > r.h / 2) {
                return Some(Side::Left);
            }
            if x == ex {
                return Some(Side::Right);
            }
        }
    }
    if vsplit {
        if r.y == 0 && y == r.h && x <= r.w / 2 {
            return Some(Side::Bottom);
        }
        if r.y != 0 && y + 1 == r.y && x > r.w / 2 {
            return Some(Side::Top);
        }
    } else if (r.x == 0 || x >= r.x) && x <= ex {
        if r.y != 0 && y + 1 == r.y {
            return Some(Side::Top);
        }
        if y == ey {
            return Some(Side::Bottom);
        }
    }
    None
}

/// The character `lines` draws a border cell of tmux's type `cell` (one
/// less than its `CELL_TOPBOTTOM` … `CELL_JOIN`) with: tmux 3.6's
/// `CELL_BORDERS` (as UTF-8), `tty_acs_double_borders`,
/// `tty_acs_heavy_borders` and `SIMPLE_BORDERS`.
fn border_char(lines: PaneLines, cell: usize) -> &'static str {
    const SINGLE: [&str; 11] = ["│", "─", "┌", "┐", "└", "┘", "┬", "┴", "├", "┤", "┼"];
    const DOUBLE: [&str; 11] = ["║", "═", "╔", "╗", "╚", "╝", "╦", "╩", "╠", "╣", "╬"];
    const HEAVY: [&str; 11] = ["┃", "━", "┏", "┓", "┗", "┛", "┳", "┻", "┣", "┫", "╋"];
    const SIMPLE: [&str; 11] = ["|", "-", "+", "+", "+", "+", "+", "+", "+", "+", "+"];
    let set = match lines {
        PaneLines::Double => &DOUBLE,
        PaneLines::Heavy => &HEAVY,
        PaneLines::Simple => &SIMPLE,
        PaneLines::Spaces => return " ",
        PaneLines::Single | PaneLines::Number => &SINGLE,
    };
    set[cell]
}

/// Draw one pane. Returns its cursor position on screen when shown.
/// How a pane's modes draw: copy mode's selection and search matches, and
/// clock mode's digits.
struct PaneStyles {
    selection: Style,
    matched: Style,
    current: Style,
    mark: Style,
    position: Style,
    position_format: String,
    clock: Style,
    clock_style: tmxr_config::ClockModeStyle,
    theme: ThemeColours,
}

fn draw_pane(
    srv: &Server,
    pid: PaneId,
    r: hjkl_layout::LayoutRect,
    buf: &mut Buffer,
    max: Size,
    copy: &PaneStyles,
    links: &RefCell<Links>,
) -> Option<Position> {
    let pane = srv.panes.get(&pid)?;
    let w = r.w.min(max.width.saturating_sub(r.x));
    let h = r.h.min(max.height.saturating_sub(r.y));
    let base = pane_default_style(srv, pid, &copy.theme);
    if pane.clock {
        draw_clock(buf, Rect::new(r.x, r.y, w, h), copy.clock, copy.clock_style);
        return None;
    }
    if let Some(cm) = &pane.copy {
        let current = cm.current_match();
        // tmux's window_copy_update_style: the mark's line in the mark's
        // style, the marked cell with its colours swapped, and a match's
        // colours swapped there too.
        let swapped = |s: Style| Style {
            fg: s.bg,
            bg: s.fg,
            ..s
        };
        for row in 0..h {
            let y = cm.top + usize::from(row);
            let line = cm.lines.get(y);
            let matches = cm.match_spans(y);
            for col in 0..w {
                let x = usize::from(col);
                let cell = line.and_then(|l| l.cell(x));
                let link = cell.as_ref().and_then(|c| crate::copy::link_of(&c.style));
                let mut style = with_palette(
                    with_default_colours(
                        cell.as_ref()
                            .map(|c| Style {
                                underline_color: None,
                                ..c.style
                            })
                            .unwrap_or_default(),
                        base,
                    ),
                    pane.emu.palette(),
                );
                let marked = cm.mark_at() == Some((y, x));
                if cm.mark_at().is_some_and(|(my, _)| my == y) {
                    style = style.patch(if marked {
                        swapped(copy.mark)
                    } else {
                        copy.mark
                    });
                }
                if let Some(m) = matches.iter().find(|m| (m.from..m.to).contains(&x)) {
                    let found = if current == Some(m.start) {
                        copy.current
                    } else {
                        copy.matched
                    };
                    style = style.patch(if marked { swapped(found) } else { found });
                }
                if cm.selected(y, x) {
                    style = style.patch(copy.selection);
                }
                if y == cm.cy && usize::from(col) == cm.cx {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                let sym = cell
                    .as_ref()
                    .map_or(" ", |c| if c.symbol.is_empty() { " " } else { &c.symbol });
                if let Some(out) = buf.cell_mut((r.x + col, r.y + row)) {
                    out.set_symbol(sym).set_style(style);
                    let screen = pane.emu.screen();
                    let link = link.and_then(|id| screen.hyperlink(id));
                    let underline = cell.map_or(crate::copy::Underline::NONE, |c| c.underline);
                    if link.is_some() || !underline.is_plain() {
                        out.underline_color = links.borrow_mut().carrier(link, underline);
                    }
                }
            }
        }
        // The cursor past the last column (a rectangle's end of line) shows
        // as a `$` at the row's right edge, as tmux's window_copy_write_line.
        if cm.cx >= usize::from(w)
            && let Some(row) = cm
                .cy
                .checked_sub(cm.top)
                .and_then(|y| u16::try_from(y).ok())
            && row < h
            && let Some(out) = buf.cell_mut((r.x + w - 1, r.y + row))
        {
            out.set_symbol("$").set_style(base);
        }
        // tmux's position indicator: `copy-mode-position-format` drawn
        // over the top line, unless `toggle-position` hid it. A count being
        // typed shows there instead, where tmux prompts `(repeat)`.
        let text = match cm.count {
            0 if cm.hide_position => String::new(),
            0 => format::expand(&copy.position_format, &Vars::for_pane(srv, Some(pid), None)),
            n => format!("#[align=right](repeat) {n}"),
        };
        if !text.is_empty() {
            crate::format_draw::draw_at_themed(
                buf,
                (r.x, r.y),
                w,
                copy.position,
                &text,
                false,
                &copy.theme,
            );
        }
        return None;
    }
    draw_screen(&pane.emu, buf, Rect::new(r.x, r.y, w, h), base, links)
}

/// The colours pane `pid`'s cells take where its program set none, as
/// tmux's tty_default_colours: `window-active-style`'s for its window's
/// active pane, where that sets a colour, else `window-style`'s. Only the
/// foreground and background.
fn pane_default_style(srv: &Server, pid: PaneId, theme: &ThemeColours) -> Style {
    let colours = pane_default_colours(srv, pid);
    let fg = colours.fg.map(|c| colour(c, theme));
    let bg = colours.bg.map(|c| colour(c, theme));
    Style {
        fg,
        bg,
        ..Style::default()
    }
}

/// [`pane_default_style`]'s colours as tmux's: none where it is the
/// terminal's default (`#{pane_fg}` / `#{pane_bg}`).
pub(crate) fn pane_default_colours(srv: &Server, pid: PaneId) -> format::Style {
    let Some(pane) = srv.panes.get(&pid) else {
        return format::Style::default();
    };
    let options = srv.pane_options(pid);
    let vars = Vars::for_pane(srv, Some(pid), None);
    let parse = |spec: &str| {
        let mut s = format::Style::default();
        s.apply(&format::expand(spec, &vars));
        s
    };
    let inactive = parse(&options.window_style);
    let active = srv
        .windows
        .get(&pane.window)
        .is_some_and(|w| w.active == pid)
        .then(|| parse(&options.window_active_style));
    let set = |c: Option<Colour>| c.filter(|c| *c != Colour::Default);
    // Under each style, the colour the program set (OSC 10 / 11), as tmux's
    // tty_window_default_style; the active pane's style with it under goes
    // first, so the program's colour wins over `window-style` there.
    let (palette_fg, palette_bg) = pane.emu.palette_colours();
    let palette = |rgb: Option<u32>| {
        rgb.map(|c| {
            let [_, r, g, b] = c.to_be_bytes();
            Colour::Rgb(r, g, b)
        })
    };
    let pick = |a: Option<Colour>, w: Option<Colour>, p: Option<u32>| match &active {
        Some(_) => set(a).or_else(|| palette(p)).or_else(|| set(w)),
        None => set(w).or_else(|| palette(p)),
    };
    format::Style {
        fg: pick(active.as_ref().and_then(|a| a.fg), inactive.fg, palette_fg),
        bg: pick(active.as_ref().and_then(|a| a.bg), inactive.bg, palette_bg),
        ..format::Style::default()
    }
}

/// `style` with each of the 256 colours the pane's program set (OSC 4) as
/// it set it, as tmux draws a pane's cells through its palette.
fn with_palette(style: Style, palette: &tmxr_term::palette::Palette) -> Style {
    let map = |c: Option<Color>| match c {
        Some(Color::Indexed(n)) => palette.get(n).map_or(c, |rgb| {
            let [_, r, g, b] = rgb.to_be_bytes();
            Some(Color::Rgb(r, g, b))
        }),
        _ => c,
    };
    Style {
        fg: map(style.fg),
        bg: map(style.bg),
        ..style
    }
}

/// `style` with `base`'s colours where it has the terminal's default.
fn with_default_colours(style: Style, base: Style) -> Style {
    let unset = |c: Option<Color>| c.is_none_or(|c| c == Color::Reset);
    Style {
        fg: if unset(style.fg) {
            base.fg.or(style.fg)
        } else {
            style.fg
        },
        bg: if unset(style.bg) {
            base.bg.or(style.bg)
        } else {
            style.bg
        },
        ..style
    }
}

/// Draw a program's screen into `area`, as it shows it (the frame it holds
/// while it holds one). Returns where its cursor is, if shown and inside
/// the area.
fn draw_screen(
    emu: &tmxr_term::Emulator,
    buf: &mut Buffer,
    area: Rect,
    base: Style,
    links: &RefCell<Links>,
) -> Option<Position> {
    let screen = emu.shown();
    let palette = emu.palette();
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(out) = buf.cell_mut((area.x + col, area.y + row)) else {
                continue;
            };
            match screen.cell(row, col) {
                Some(c) if c.is_wide_continuation() => {
                    out.set_symbol(" ");
                }
                Some(c) => {
                    let sym = if c.has_contents() { c.contents() } else { " " };
                    out.set_symbol(sym).set_style(with_palette(
                        with_default_colours(cell_style(c), base),
                        palette,
                    ));
                    let link = c.hyperlink_id().and_then(|id| screen.hyperlink(id));
                    let underline = crate::copy::Underline::of(c);
                    if link.is_some() || !underline.is_plain() {
                        out.underline_color = links.borrow_mut().carrier(link, underline);
                    }
                }
                None => {
                    out.set_symbol(" ").set_style(with_palette(base, palette));
                }
            }
        }
    }
    if screen.hide_cursor() {
        return None;
    }
    let (cy, cx) = screen.cursor_position();
    (cy < area.height && cx < area.width).then(|| Position::new(area.x + cx, area.y + cy))
}

fn draw_status(srv: &Server, id: ClientId, buf: &mut Buffer, cols: u16, rows: u16) -> StatusRanges {
    let ranges = StatusRanges::default();
    let Some(att) = srv.clients.get(&id).and_then(|c| c.att.as_ref()) else {
        return ranges;
    };
    // `status off`: no line, and nothing on it to click.
    let lines = drawn_status_rows(srv, att);
    if lines == 0 || rows < lines + 1 {
        return ranges;
    }
    let y = status_row(srv, att, rows);
    let Some(session) = srv.sessions.get(&shown(srv, att)) else {
        return ranges;
    };
    let active = srv.active_pane_of_session(session.id);
    let vars = Vars {
        session: Some(session.id),
        ..Vars::for_pane(srv, active, Some(id))
    };
    let opts = srv.session_options(session.id);
    // status-fg / status-bg over status-style unless `default`, as tmux's
    // status_redraw.
    let mut spec = opts.status_style.clone();
    for (side, colour) in [("fg", &opts.status_fg), ("bg", &opts.status_bg)] {
        if &**colour != "default" {
            let _ = write!(spec, ",{side}={colour}");
        }
    }
    let base = style_option(&spec, &vars);
    let theme = ThemeColours::resolve(srv, &vars);
    // The lines after the first, each its status-format item expanded and
    // laid out as tmux's format_draw; they stay under a message or prompt.
    let item = |line: u16| {
        tmxr_config::OptionValue::items(&opts.status_format)
            .and_then(|items| items.get(&u32::from(line)))
            .map_or("", String::as_str)
    };
    for line in 1..lines {
        let text = format::expand_time(item(line), &vars);
        crate::format_draw::draw_themed(buf, y + line, cols, base, &text, &theme);
    }
    clear_row(buf, y, cols, base);

    // A message or prompt takes message-line's line (the last there is if
    // fewer), as tmux's: over the first, it is all that line shows.
    let ask_row = y + opts.message_line.line().min(lines.saturating_sub(1));
    if draw_ask(buf, att, &opts, &vars, &theme, ask_row, cols) && ask_row == y {
        return ranges;
    }

    // The first line drawn from its format, tmux's default unless set, its
    // clicks from its ranges.
    let text = format::expand_time(item(0), &vars);
    status_ranges(&crate::format_draw::draw_themed(
        buf, y, cols, base, &text, &theme,
    ))
}

/// `row` cleared to blanks in `style`.
fn clear_row(buf: &mut Buffer, row: u16, cols: u16, style: Style) {
    buf.set_style(Rect::new(0, row, cols, 1), style);
    for x in 0..cols {
        if let Some(c) = buf.cell_mut((x, row)) {
            c.set_symbol(" ");
        }
    }
}

/// The visible slice of a command prompt for a row of `cols` columns: the
/// starting index in `p.input`, the rendered text (`prompt` + visible input),
/// and the cursor's screen column.
///
/// When `prompt + input` exceeds `cols`, the input scrolls horizontally so the
/// prompt prefix stays visible and the cursor remains on screen.
fn prompt_view(p: &crate::overlay::Prompt, cols: u16) -> (usize, String, u16) {
    let cols_usize = usize::from(cols);
    if cols_usize == 0 {
        return (0, String::new(), 0);
    }
    let prompt_w = Line::raw(p.prompt.as_str()).width();
    let cursor = p.cursor.min(p.input.len());
    if prompt_w >= cols_usize {
        return (cursor, p.prompt.clone(), cols.saturating_sub(1));
    }
    let avail = cols_usize - prompt_w;
    let char_w = |c: char| {
        let mut buf = [0u8; 4];
        Line::raw(&*c.encode_utf8(&mut buf)).width()
    };
    let cursor_w = p.input.get(cursor).map_or(1, |&c| char_w(c).max(1));
    let mut before_w: usize = p.input[..cursor].iter().map(|&c| char_w(c)).sum();
    let mut start = 0;
    while start < cursor && before_w + cursor_w > avail {
        before_w -= char_w(p.input[start]);
        start += 1;
    }
    if start > 0 {
        while start < cursor && char_w(p.input[start]) == 0 {
            start += 1;
        }
    }
    let mut text = p.prompt.clone();
    let mut used = 0;
    for &c in &p.input[start..] {
        let w = char_w(c);
        if used + w > avail {
            break;
        }
        text.push(c);
        used += w;
    }
    let cursor_x = ((prompt_w + before_w) as u16).min(cols.saturating_sub(1));
    (start, text, cursor_x)
}

/// `att`'s message, prompt or y/n question drawn on `row`, if it has one:
/// a `display-message` text laid out by its styles as tmux's, any other as
/// it is, in message-style (message-command-style in vi's command mode).
fn draw_ask(
    buf: &mut Buffer,
    att: &crate::server::Attached,
    opts: &tmxr_config::SessionOptions,
    vars: &Vars<'_>,
    theme: &ThemeColours,
    row: u16,
    cols: u16,
) -> bool {
    let message_style = style_option(&opts.message_style, vars);
    let (style, text, styled) = match (&att.message, &att.overlay) {
        (Some((msg, _)), _) => (message_style, msg.clone(), att.message_styled),
        (None, Some(Overlay::Prompt(p))) => {
            let style = if p.command_mode {
                style_option(&opts.message_command_style, vars)
            } else {
                message_style
            };
            let (_, text, _) = prompt_view(p, cols);
            (style, text, false)
        }
        (None, Some(Overlay::Confirm { prompt, .. })) => (message_style, prompt.clone(), false),
        _ => return false,
    };
    if styled {
        crate::format_draw::draw_themed(buf, row, cols, style, &text, theme);
    } else {
        clear_row(buf, row, cols, style);
        buf.set_stringn(0, row, &text, usize::from(cols), style);
    }
    true
}

/// What clicks reach on a line `format_draw` drew, from its ranges: the
/// left part up to the last left range's end, the right part from the
/// first right range's start, and each window's, pane's, session's and user
/// range's cells.
fn status_ranges(spans: &[(u16, u16, crate::format_draw::Range)]) -> StatusRanges {
    use crate::format_draw::Range;
    let mut ranges = StatusRanges::default();
    for (start, end, range) in spans {
        let (start, end) = (*start, *end);
        match range {
            Range::Left => ranges.left_end = ranges.left_end.max(end),
            Range::Right => ranges.right_start = ranges.right_start.min(start),
            Range::None => {}
            _ => match ranges.targets.last_mut() {
                Some(last) if last.2 == *range && last.1 == start => last.1 = end,
                _ => ranges.targets.push((start, end, range.clone())),
            },
        }
    }
    ranges
}

/// The rows the status line takes on `att`'s screen: its session's, or
/// one over the window's last row while a message or prompt shows with
/// `status off`, as tmux's screen_redraw_set_context.
fn drawn_status_rows(srv: &Server, att: &crate::server::Attached) -> u16 {
    let lines = srv.status_rows(shown(srv, att));
    let asking = matches!(
        att.overlay,
        Some(Overlay::Prompt(_) | Overlay::Confirm { .. })
    );
    if att.message.is_some() || asking {
        lines.max(1)
    } else {
        lines
    }
}

/// The client row `att`'s status line, message or prompt is drawn on: the
/// first with `status-position top`, else the first of the bottom rows it
/// takes.
fn status_row(srv: &Server, att: &crate::server::Attached, rows: u16) -> u16 {
    if srv.status_at_top(shown(srv, att)) {
        0
    } else {
        rows.saturating_sub(drawn_status_rows(srv, att))
    }
}

/// Draw the open overlay. Returns a cursor position if it wants one.
fn draw_overlay(
    srv: &Server,
    id: ClientId,
    buf: &mut Buffer,
    cols: u16,
    rows: u16,
    links: &RefCell<Links>,
) -> Option<Position> {
    let att = srv.clients.get(&id)?.att.as_ref()?;
    let vars = Vars::for_pane(srv, None, Some(id));
    let opts = srv.client_window_options(id);
    let theme = ThemeColours::resolve(srv, &vars);
    let mode_style = style_option(&opts.mode_style, &vars);
    let border = style_option(&opts.pane_active_border_style, &vars);
    let (top, y) = window_rows(srv, att, rows);
    // A menu's or popup's own style (-s, -S, -H), else the option's.
    let look = |spec: &Option<String>, option: &str| {
        style_option(spec.as_deref().unwrap_or(option), &vars)
    };
    let menu_styles = |l: &crate::overlay::BoxLook| {
        (
            look(&l.style, &opts.menu_style),
            look(&l.border_style, &opts.menu_border_style),
            look(&l.selected_style, &opts.menu_selected_style),
        )
    };
    match att.overlay.as_ref()? {
        Overlay::Prompt(p) => {
            let (start, _, x) = prompt_view(p, cols);
            // Tab's menu: its names under the word, against the status line.
            if let Some(open) = &p.menu {
                let mut menu = open.menu.clone();
                menu.look.lines = crate::overlay::Lines::of(opts.menu_border_lines);
                let lead: String = p.input[start.min(open.word.0)..open.word.0]
                    .iter()
                    .collect();
                let word_x = Line::raw(format!("{}{lead}{}", p.prompt, open.prefix)).width() as u16;
                let row = status_row(srv, att, rows);
                let (_, h) = menu.size();
                let top_row = if srv.status_at_top(shown(srv, att)) {
                    row + 1
                } else {
                    row.saturating_sub(h)
                };
                menu.at = Some((word_x.saturating_sub(2), top_row));
                menu.draw_themed(buf, cols, rows, menu_styles(&menu.look), &theme);
            }
            let y = status_row(srv, att, rows);
            Some(Position::new(x, y))
        }
        Overlay::Confirm { .. } => None,
        Overlay::Panes { labels, .. } => {
            let win = srv
                .sessions
                .get(&att.session)
                .and_then(|s| s.current_window())
                .and_then(|w| srv.windows.get(&w))?;
            let label_style = |colour: &str| {
                style_option(&format!("fg={colour}"), &vars)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            };
            let opts = srv.session_options(att.session);
            let other = label_style(&opts.display_panes_colour);
            let active = label_style(&opts.display_panes_active_colour);
            for (pid, r) in srv.pane_cells(win.id) {
                let Some((label, _)) = labels.iter().find(|(_, p)| *p == pid) else {
                    continue;
                };
                let text = format!(" {label} ");
                let w = text.len() as u16;
                let x = r.x + r.w.saturating_sub(w) / 2;
                let row = top + r.y + r.h / 2;
                if row < y {
                    let style = if pid == win.active { active } else { other };
                    buf.set_stringn(x, row, &text, usize::from(r.w), style);
                }
            }
            None
        }
        Overlay::Text { lines, top: first } => {
            let area = Rect::new(0, top, cols, y - top);
            Clear.render(area, buf);
            let shown = lines.iter().skip(*first).take(usize::from(y - top));
            for (i, line) in shown.enumerate() {
                buf.set_stringn(0, top + i as u16, line, usize::from(cols), Style::default());
            }
            let tag = format!("[{}/{}]", first + 1, lines.len());
            let tw = tag.len() as u16;
            if tw < cols {
                buf.set_string(cols - tw, top, &tag, mode_style);
            }
            None
        }
        Overlay::Picker(p) => {
            draw_picker(srv, p, buf, cols, (top, y), (border, mode_style), &theme)
        }
        Overlay::Menu(m) => {
            m.draw_themed(buf, cols, rows, menu_styles(&m.look), &theme);
            None
        }
        Overlay::Popup(p) => {
            let area = p.rect.intersection(Rect::new(0, 0, cols, rows));
            Clear.render(area, buf);
            buf.set_style(area, look(&p.look.style, &opts.popup_style));
            if p.border {
                let lines = p.look.lines.unwrap_or_default();
                let style = look(&p.look.border_style, &opts.popup_border_style);
                draw_box_themed(buf, area, lines, style, &p.title, &theme);
            }
            let inner = p.inner().intersection(area);
            let cursor = draw_screen(&p.emu, buf, inner, Style::default(), links);
            cursor.filter(|_| !p.exited)
        }
    }
}

/// Most rows the picker list takes when a preview sits under it.
const PICKER_LIST_ROWS: u16 = 15;
/// The title client `id`'s terminal gets: `set-titles-string` for its
/// session's active pane, when that session has `set-titles` on. Control
/// characters are dropped, so a program's title cannot carry escape
/// sequences to the terminal.
pub fn title(srv: &Server, id: ClientId) -> Option<String> {
    let session = srv.clients.get(&id)?.att.as_ref()?.session;
    let opts = srv.session_options(session);
    if !opts.set_titles {
        return None;
    }
    let vars = Vars::for_pane(srv, srv.active_pane_of_session(session), Some(id));
    let title = format::expand_time(&opts.set_titles_string, &vars);
    Some(title.chars().filter(|c| !c.is_control()).collect())
}

/// Fewest rows worth giving a preview.
const PREVIEW_MIN_ROWS: u16 = 3;

/// The window's rows, `top..y`, on a client `rows` high: where overlays
/// are drawn, the status line's rows left out.
fn window_rows(srv: &Server, att: &crate::server::Attached, rows: u16) -> (u16, u16) {
    let top = srv.window_top(shown(srv, att));
    (
        top,
        top + rows.saturating_sub(srv.status_rows(shown(srv, att))),
    )
}

/// The picker's close button, on its top border.
const PICKER_CLOSE: &str = "[X]";

/// Where the picker overlay's parts go, for drawing it and for finding
/// what a click is on.
struct PickerLayout {
    /// The box, border included.
    area: Rect,
    /// Inside the border: the query row, then the list.
    inner: Rect,
    /// The matches the list shows, by index.
    shown: std::ops::Range<usize>,
    /// The rows the list takes when a preview sits under it.
    list_rows: u16,
    /// The pane previewed under the list, with the rows it may take.
    preview: Option<(PaneId, u16)>,
}

impl PickerLayout {
    /// The picker laid out in the window's rows `top..y` of a client
    /// `cols` wide: centred, a list under the query and, for windows, a
    /// preview of the highlighted entry's active pane when there is room.
    fn new(srv: &Server, p: &PickerOverlay, cols: u16, (top, y): (u16, u16)) -> Self {
        let picker = &p.picker;
        let preview_pane = p.previewed().and_then(|v| {
            let window = match v {
                Previewed::Session(_) => return None,
                Previewed::Window(s, i) => *srv.sessions.get(&s)?.windows.get(&i)?,
            };
            srv.windows.get(&window).map(|w| w.active)
        });
        let w = cols
            .saturating_sub(4)
            .clamp(10, if preview_pane.is_some() { 100 } else { 70 });
        let list_rows = (picker.matched() as u16).clamp(1, PICKER_LIST_ROWS);
        let list_h = list_rows + 3;
        let room = y.saturating_sub(top).saturating_sub(2);
        let preview_rows = match preview_pane {
            Some(_) => room.saturating_sub(list_h + 1),
            None => 0,
        };
        let preview_rows = if preview_rows >= PREVIEW_MIN_ROWS {
            preview_rows
        } else {
            0
        };
        let h = if preview_rows > 0 {
            list_h + 1 + preview_rows
        } else {
            list_h
        }
        .min(room)
        .max(4);
        let area = Rect::new(
            (cols.saturating_sub(w)) / 2,
            top + y.saturating_sub(top).saturating_sub(h) / 2,
            w.min(cols),
            h,
        );
        let inner = Block::default().borders(Borders::ALL).inner(area);
        let list_space = if preview_rows > 0 {
            list_rows
        } else {
            inner.height.saturating_sub(1)
        };
        let visible = usize::from(list_space);
        let matched = picker.matched();
        let start = picker
            .selected
            .saturating_sub(visible.saturating_sub(1))
            .min(matched.saturating_sub(visible.min(matched)));
        let end = (start + visible).min(matched);
        Self {
            area,
            inner,
            shown: start..end,
            list_rows,
            preview: preview_pane
                .filter(|_| preview_rows > 0)
                .map(|pid| (pid, preview_rows)),
        }
    }

    /// The first column of the close button, a cell in from the top
    /// border's right corner; none on a box too narrow to keep it clear of
    /// the title.
    fn close_x(&self) -> Option<u16> {
        let w = PICKER_CLOSE.len() as u16;
        (self.area.width >= PICKER_CLOSE_MIN_WIDTH).then(|| self.area.right() - 2 - w)
    }

    /// What a click at (`col`, `row`) is on.
    fn hit(&self, col: u16, row: u16) -> Option<PickerHit> {
        if let Some(x) = self.close_x()
            && row == self.area.y
            && (x..x + PICKER_CLOSE.len() as u16).contains(&col)
        {
            return Some(PickerHit::Close);
        }
        let first = self.inner.y + 1;
        let i = usize::from(row.checked_sub(first)?);
        (i < self.shown.len() && col >= self.inner.x && col < self.inner.right())
            .then(|| PickerHit::Row(self.shown.start + i))
    }
}

/// Narrowest picker box that shows the close button: room for a title as
/// long as ` sessions 99/99 ` beside it.
const PICKER_CLOSE_MIN_WIDTH: u16 = 24;

/// What a click on the picker is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerHit {
    /// The close button.
    Close,
    /// The list's row for match `n`.
    Row(usize),
}

/// What a click at (`col`, `row`) on client `id`'s picker is on, laid out
/// as [`draw_picker`] draws it.
pub fn picker_hit(srv: &Server, id: ClientId, col: u16, row: u16) -> Option<PickerHit> {
    let att = srv.clients.get(&id)?.att.as_ref()?;
    let Some(Overlay::Picker(p)) = &att.overlay else {
        return None;
    };
    PickerLayout::new(srv, p, att.cols, window_rows(srv, att, att.rows)).hit(col, row)
}

/// The picker overlay: query row, matches, and for windows a preview of
/// the highlighted entry's active pane (a session's is the whole client,
/// [`shown`]), centred in the window's rows `top..y`, with a close button
/// on its top border. Returns the query cursor while typing.
fn draw_picker(
    srv: &Server,
    p: &PickerOverlay,
    buf: &mut Buffer,
    cols: u16,
    window: (u16, u16),
    (border, mode_style): (Style, Style),
    theme: &ThemeColours,
) -> Option<Position> {
    let picker = &p.picker;
    let layout = PickerLayout::new(srv, p, cols, window);
    let (area, inner) = (layout.area, layout.inner);
    Clear.render(area, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(format!(
            " {} {}/{} ",
            picker.title(),
            picker.matched(),
            picker.total()
        ));
    block.render(area, buf);
    if let Some(x) = layout.close_x() {
        buf.set_string(x, area.y, PICKER_CLOSE, border);
    }
    if inner.height == 0 {
        return None;
    }
    let query = p.query();
    Paragraph::new(Line::from(vec![
        Span::styled("> ", border),
        Span::raw(query.clone()),
    ]))
    .render(Rect::new(inner.x, inner.y, inner.width, 1), buf);
    let start = layout.shown.start;
    // Matched characters take the picker's accent: the active border
    // colour, like its frame and prompt.
    let highlight = border.add_modifier(Modifier::BOLD);
    for (i, (label, hits, _)) in picker.visible_rows(layout.shown).into_iter().enumerate() {
        let row = inner.y + 1 + i as u16;
        let selected = start + i == picker.selected;
        let base = if selected {
            mode_style
        } else {
            Style::default()
        };
        let news = p.news_at(&label);
        let spans: Vec<Span> = if p.styled {
            let mut current = base;
            let mut ci = 0usize;
            let mut out = Vec::new();
            for piece in format::draw_pieces(&label) {
                match piece {
                    format::Piece::Style(spec) => {
                        for item in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
                            if item == "default" || item == "none" {
                                current = base;
                            } else {
                                let mut s = format::Style::default();
                                s.apply(item);
                                current = apply_themed(current, &s, theme);
                            }
                        }
                    }
                    format::Piece::Text(chunk) => {
                        for ch in chunk.chars() {
                            let st = if hits.contains(&ci) {
                                base.patch(highlight)
                            } else if news == Some(ci) {
                                base.fg(Color::Green).add_modifier(Modifier::BOLD)
                            } else {
                                current
                            };
                            out.push(Span::styled(ch.to_string(), st));
                            ci += 1;
                        }
                    }
                }
            }
            out
        } else {
            label
                .chars()
                .enumerate()
                .map(|(ci, ch)| {
                    let st = if hits.contains(&ci) {
                        base.patch(highlight)
                    } else if news == Some(ci) {
                        base.fg(Color::Green).add_modifier(Modifier::BOLD)
                    } else {
                        base
                    };
                    Span::styled(ch.to_string(), st)
                })
                .collect()
        };
        if selected {
            buf.set_style(Rect::new(inner.x, row, inner.width, 1), mode_style);
        }
        Paragraph::new(Line::from(spans)).render(Rect::new(inner.x, row, inner.width, 1), buf);
    }
    if let Some((pid, preview_rows)) = layout.preview {
        let sep = inner.y + 1 + layout.list_rows;
        buf.set_string(
            inner.x,
            sep,
            "\u{2500}".repeat(usize::from(inner.width)),
            border,
        );
        let rows = preview_rows.min(inner.y + inner.height - sep - 1);
        draw_preview(
            srv,
            pid,
            buf,
            Rect::new(inner.x, sep + 1, inner.width, rows),
        );
    }
    if !p.typing() {
        return None;
    }
    let x = inner.x + 2 + Line::raw(query).width() as u16;
    Some(Position::new(
        x.min(inner.x + inner.width.saturating_sub(1)),
        inner.y,
    ))
}

/// A pane's screen in `area`: the rows up to its cursor (its latest output),
/// cropped on the right.
fn draw_preview(srv: &Server, pane: PaneId, buf: &mut Buffer, area: Rect) {
    let Some(p) = srv.panes.get(&pane) else {
        return;
    };
    let screen = p.emu.screen();
    let (cursor_row, _) = screen.cursor_position();
    let first = (cursor_row + 1).saturating_sub(area.height);
    for row in 0..area.height {
        for col in 0..area.width {
            let cell = screen.cell(first + row, col);
            let style = with_palette(cell.map(cell_style).unwrap_or_default(), p.emu.palette());
            let sym = cell
                .map(vt1k::Cell::contents)
                .filter(|s| !s.is_empty())
                .unwrap_or(" ");
            if let Some(out) = buf.cell_mut((area.x + col, area.y + row)) {
                out.set_symbol(sym).set_style(style);
            }
        }
    }
}

/// tmux's clock font: 5x5 cells per glyph, `#` painted.
const CLOCK_FONT: [[&str; 5]; 14] = [
    ["#####", "#...#", "#...#", "#...#", "#####"], // 0
    ["....#", "....#", "....#", "....#", "....#"], // 1
    ["#####", "....#", "#####", "#....", "#####"], // 2
    ["#####", "....#", "#####", "....#", "#####"], // 3
    ["#...#", "#...#", "#####", "....#", "....#"], // 4
    ["#####", "#....", "#####", "....#", "#####"], // 5
    ["#####", "#....", "#####", "#...#", "#####"], // 6
    ["#####", "....#", "....#", "....#", "....#"], // 7
    ["#####", "#...#", "#####", "#...#", "#####"], // 8
    ["#####", "#...#", "#####", "....#", "#####"], // 9
    [".....", "..#..", ".....", "..#..", "....."], // :
    ["#####", "#...#", "#####", "#...#", "#...#"], // A
    ["#####", "#...#", "#####", "#....", "#...."], // P
    ["#...#", "##.##", "#.#.#", "#...#", "#...#"], // M
];

/// Clock mode: the local time in big digits in the middle of the pane, or as
/// plain text when the pane is too small for them, laid out as tmux's
/// `window_clock_draw_screen`.
fn draw_clock(buf: &mut Buffer, area: Rect, colour: Style, style: tmxr_config::ClockModeStyle) {
    Clear.render(area, buf);
    let Some((h, m, s)) = tmxr_command::localtime::hour_minute_second() else {
        return;
    };
    let text = style.text(h, m, s);
    let len = text.chars().count() as u16;
    if area.width < 6 * len || area.height < 6 {
        if area.width >= len && area.height != 0 {
            let x = area.x + area.width / 2 - len / 2;
            let y = area.y + area.height / 2;
            buf.set_stringn(x, y, &text, usize::from(area.width), colour);
        }
        return;
    }
    // A blank (the 12-hour clock's padding and gap) takes a glyph's room.
    let glyphs: Vec<Option<usize>> = text
        .chars()
        .map(|c| match c {
            '0'..='9' => c.to_digit(10).map(|d| d as usize),
            ':' => Some(10),
            'A' => Some(11),
            'P' => Some(12),
            'M' => Some(13),
            _ => None,
        })
        .collect();
    let paint = Style::default().bg(colour.fg.unwrap_or(Color::Blue));
    let x0 = area.x + area.width / 2 - 3 * len;
    let y0 = area.y + area.height / 2 - 3;
    for (i, g) in glyphs.iter().enumerate() {
        let Some(g) = g else {
            continue;
        };
        for (row, bits) in CLOCK_FONT[*g].iter().enumerate() {
            for (col, bit) in bits.chars().enumerate() {
                if bit == '#'
                    && let Some(cell) = buf.cell_mut((x0 + (i * 6 + col) as u16, y0 + row as u16))
                {
                    cell.set_symbol(" ").set_style(paint);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmxr_command::MouseLocation as L;

    #[test]
    fn style_attributes_reach_the_terminal() {
        let mut st = format::Style::default();
        st.apply("strikethrough,blink,hidden");
        let out = apply(Style::default(), &st);
        for m in [
            Modifier::CROSSED_OUT,
            Modifier::SLOW_BLINK,
            Modifier::HIDDEN,
        ] {
            assert!(out.add_modifier.contains(m), "{m:?}");
        }
        st.apply("noblink");
        assert!(apply(out, &st).sub_modifier.contains(Modifier::SLOW_BLINK));
    }

    #[test]
    fn status_clicks_land_on_left_windows_gap_and_right() {
        use crate::format_draw::Range;
        let r = StatusRanges {
            targets: vec![
                (5, 10, Range::Window(0)),
                (10, 14, Range::Window(1)),
                (14, 16, Range::Session(2)),
            ],
            left_end: 5,
            right_start: 30,
        };
        assert_eq!(r.at(0), (L::StatusLeft, None));
        assert_eq!(r.at(4), (L::StatusLeft, None));
        assert_eq!(r.at(5), (L::Status, Some(&Range::Window(0))));
        assert_eq!(r.at(13), (L::Status, Some(&Range::Window(1))));
        assert_eq!(r.at(15), (L::Status, Some(&Range::Session(2))));
        assert_eq!(r.at(16), (L::StatusDefault, None));
        assert_eq!(r.at(30), (L::StatusRight, None));
        // A message over the status line: nothing to click on.
        assert_eq!(StatusRanges::default().at(3), (L::StatusDefault, None));
    }

    fn make_prompt(prompt: &str, input: &str, cursor: usize) -> crate::overlay::Prompt {
        let Overlay::Prompt(mut p) = Overlay::prompt(prompt.into(), input.into(), None) else {
            unreachable!()
        };
        p.cursor = cursor;
        *p
    }

    #[test]
    fn prompt_view_scrolls_horizontally_to_keep_cursor_visible() {
        // Fits without scrolling: ":" (1) + "abcde" (5) + cursor (1) <= 10.
        let p = make_prompt(":", "abcde", 5);
        assert_eq!(prompt_view(&p, 10), (0, ":abcde".into(), 6));

        // Cursor at end of long input: ":" stays visible and input scrolls so
        // cursor sits on the last column (9) after the last char.
        let p = make_prompt(":", "abcdefghijklmno", 15);
        assert_eq!(prompt_view(&p, 10), (7, ":hijklmno".into(), 9));

        // Cursor in the middle of long input: scrolls just enough for cursor on 'k'.
        let p = make_prompt(":", "abcdefghijklmno", 10);
        assert_eq!(prompt_view(&p, 10), (2, ":cdefghijk".into(), 9));

        // Cursor back to start: scrolls back to index 0, filling available width.
        let p = make_prompt(":", "abcdefghijklmno", 0);
        assert_eq!(prompt_view(&p, 10), (0, ":abcdefghi".into(), 1));
    }

    #[test]
    fn prompt_view_handles_wide_and_multibyte_chars() {
        // Each CJK char is 2 columns wide; ":" (1) leaves 9 columns.
        // Cursor at end (5): 5 * 2 = 10 > 8, so 'あ' scrolls off, leaving 4 chars (8 cols) + cursor at col 9.
        let p = make_prompt(":", "あいうえお", 5);
        assert_eq!(prompt_view(&p, 10), (1, ":いうえお".into(), 9));

        // Cursor on 'お' (index 4, width 2): 4 * 2 + 2 = 10 > 9, so 'あ' scrolls off,
        // cursor sits at col 7 (first cell of 'お', which occupies cols 7..9).
        let p = make_prompt(":", "あいうえお", 4);
        assert_eq!(prompt_view(&p, 10), (1, ":いうえお".into(), 7));

        // Cursor at start (index 0): 4 CJK chars fit in 9 cols, 5th is clipped.
        let p = make_prompt(":", "あいうえお", 0);
        assert_eq!(prompt_view(&p, 10), (0, ":あいうえ".into(), 1));

        // Multi-byte UTF-8 accented chars (width 1 each): scroll cleanly on char boundaries.
        let p = make_prompt(":", "éééééééééé", 10);
        assert_eq!(prompt_view(&p, 6), (6, ":éééé".into(), 5));
    }

    #[test]
    fn prompt_view_handles_narrow_widths() {
        // Zero columns.
        let p = make_prompt(":", "abc", 3);
        assert_eq!(prompt_view(&p, 0), (0, String::new(), 0));

        // Prompt wider than available columns: prompt kept, cursor clamped to last column.
        let p = make_prompt("rename-window ", "abc", 3);
        assert_eq!(prompt_view(&p, 5), (3, "rename-window ".into(), 4));

        // Available width of 1 column with a wide char under cursor: does not advance past cursor.
        let p = make_prompt(":", "あいう", 1);
        assert_eq!(prompt_view(&p, 2), (1, ":".into(), 1));
    }

    #[test]
    fn theme_colours_resolve_detect_light_dark_and_terminal() {
        let (mut srv, _rx) = crate::server::testing::attached(false);
        let cid = 1;
        let mut term = ratatui::Terminal::new(crate::backend::AnsiBackend::new(80, 24)).unwrap();
        term.backend_mut()
            .set_depth(crate::backend::ColourDepth::TrueColour);
        srv.clients
            .get_mut(&cid)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .term = Some(term);

        let vars = Vars::for_pane(&srv, None, Some(cid));
        // detect with unknown client theme defaults to dark-theme-* (256+ colours -> gray70).
        let dark = ThemeColours::resolve(&srv, &vars);
        assert_eq!(
            dark.resolve_colour(Colour::Theme(format::ThemeColour::LightGrey)),
            format::parse_colour("gray70").unwrap()
        );

        // detect with light client theme uses light-theme-* (256+ colours -> gray80).
        srv.clients.get_mut(&cid).unwrap().theme = Some(ttyr::event::ColorScheme::Light);
        let light = ThemeColours::resolve(&srv, &Vars::for_pane(&srv, None, Some(cid)));
        assert_eq!(
            light.resolve_colour(Colour::Theme(format::ThemeColour::LightGrey)),
            format::parse_colour("gray80").unwrap()
        );

        // terminal mode uses ANSI fallbacks regardless of client theme.
        srv.cfg.theme = tmxr_config::Theme::Terminal;
        let ansi = ThemeColours::resolve(&srv, &Vars::for_pane(&srv, None, Some(cid)));
        assert_eq!(
            ansi.resolve_colour(Colour::Theme(format::ThemeColour::LightGrey)),
            Colour::Indexed(7)
        );
        assert_eq!(
            ansi.resolve_colour(Colour::Theme(format::ThemeColour::Red)),
            Colour::Indexed(1)
        );

        // Forced dark mode overrides light client theme; 16-colour terminal falls back to `white`.
        srv.cfg.theme = tmxr_config::Theme::Dark;
        srv.clients
            .get_mut(&cid)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .term
            .as_mut()
            .unwrap()
            .backend_mut()
            .set_depth(crate::backend::ColourDepth::Colours16);
        let dark16 = ThemeColours::resolve(&srv, &Vars::for_pane(&srv, None, Some(cid)));
        assert_eq!(
            dark16.resolve_colour(Colour::Theme(format::ThemeColour::LightGrey)),
            Colour::Indexed(7)
        );
    }

    #[test]
    fn picker_renders_inline_styles_with_theme_colours() {
        let (srv, _rx) = crate::server::testing::with_client(None);
        let picker = crate::overlay::Overlay::test_picker(
            vec![
                "#[fg=themelightgrey]first #[default]item".into(),
                "#[fg=thememagenta]marked".into(),
            ],
            true,
        );
        let Overlay::Picker(p) = picker else {
            unreachable!()
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 12));
        let mut theme_arr = ThemeColours::ansi().0;
        theme_arr[format::ThemeColour::LightGrey.index()] = Colour::Rgb(0xb3, 0xb3, 0xb3);
        theme_arr[format::ThemeColour::Magenta.index()] = Colour::Rgb(0x93, 0x70, 0xdb);
        let theme = ThemeColours(theme_arr);
        let mode_style = Style::default().fg(Color::Black).bg(Color::Yellow);
        draw_picker(
            &srv,
            &p,
            &mut buf,
            60,
            (0, 11),
            (Style::default().fg(Color::Blue), mode_style),
            &theme,
        );

        // Extract visible text from the buffer and verify no literal `#[` was drawn.
        let mut lines = Vec::new();
        for y in 0..12 {
            let line: String = (0..60).map(|x| buf[(x, y)].symbol()).collect();
            lines.push(line);
        }
        let all = lines.join("\n");
        assert!(all.contains("first item"), "row 0 text missing:\n{all}");
        assert!(all.contains("marked"), "row 1 text missing:\n{all}");
        assert!(
            !all.contains("#["),
            "literal style directive leaked:\n{all}"
        );

        // Row 0 is selected: `first ` has fg=themelightgrey on mode_style bg,
        // while `item` after `#[default]` returns to mode_style fg+bg.
        let (y0, x0) = lines
            .iter()
            .enumerate()
            .find_map(|(y, l)| l.find("first item").map(|x| (y as u16, x as u16)))
            .unwrap();
        assert_eq!(buf[(x0, y0)].fg, Color::Rgb(0xb3, 0xb3, 0xb3));
        assert_eq!(buf[(x0, y0)].bg, Color::Yellow);
        assert_eq!(buf[(x0 + 6, y0)].fg, Color::Black);
        assert_eq!(buf[(x0 + 6, y0)].bg, Color::Yellow);

        // Row 1 is unselected: `marked` has fg=thememagenta.
        let (y1, x1) = lines
            .iter()
            .enumerate()
            .find_map(|(y, l)| l.find("marked").map(|x| (y as u16, x as u16)))
            .unwrap();
        assert_eq!(buf[(x1, y1)].fg, Color::Rgb(0x93, 0x70, 0xdb));
    }

    #[test]
    fn picker_preserves_literal_directives_when_unstyled() {
        let (srv, _rx) = crate::server::testing::with_client(None);
        let picker = crate::overlay::Overlay::test_picker(
            vec![
                "option pane-border-format #[reverse]##".into(),
                "buf0: #[derive(Debug)] #[unclosed".into(),
            ],
            false,
        );
        let Overlay::Picker(p) = picker else {
            unreachable!()
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 12));
        draw_picker(
            &srv,
            &p,
            &mut buf,
            60,
            (0, 11),
            (
                Style::default().fg(Color::Blue),
                Style::default().fg(Color::Black).bg(Color::Yellow),
            ),
            &ThemeColours::ansi(),
        );

        let all: String = (0..12)
            .map(|y| (0..60).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            all.contains("option pane-border-format #[reverse]##"),
            "literal option line mangled:\n{all}"
        );
        assert!(
            all.contains("buf0: #[derive(Debug)] #[unclosed"),
            "literal buffer preview mangled:\n{all}"
        );
    }

    fn server_with_pane() -> (Server, SessionId, PaneId) {
        let (mut srv, _rx) = crate::server::testing::attached(false);
        let sid = srv
            .new_session(
                Some("sync".into()),
                std::path::PathBuf::from("/"),
                crate::model::Environment::default(),
                None,
                None,
                (80, 24),
            )
            .unwrap();
        srv.attach(1, sid);
        let pid = srv.active_pane_of_session(sid).unwrap();
        (srv, sid, pid)
    }

    #[test]
    fn synchronized_output_holds_cursor_style() {
        let (mut srv, _sid, pid) = server_with_pane();
        // Set steady block (Ps=2) before entering synchronized output.
        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[2 q");
        assert_eq!(cursor_style(&srv, 1), 2);

        // During `?2026h`, changing to steady bar (Ps=6) on the live screen
        // must not leak through `cursor_style`.
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?2026h\x1b[6 q");
        assert_eq!(srv.panes[&pid].emu.cursor_style(), 6);
        assert_eq!(cursor_style(&srv, 1), 2);

        // Ending `?2026l` exposes the new live cursor style.
        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?2026l");
        assert_eq!(cursor_style(&srv, 1), 6);
    }

    #[test]
    fn synchronized_output_holds_cursor_colour() {
        let (mut srv, _sid, pid) = server_with_pane();
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b]12;#112233\x07");
        assert_eq!(cursor_colour(&srv, 1), Some(0x11_22_33));

        // During `?2026h`, OSC 12 on the live screen must not leak through
        // `cursor_colour`.
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?2026h\x1b]12;#aabbcc\x07");
        assert_eq!(srv.panes[&pid].emu.cursor_colour(), Some(0xaa_bb_cc));
        assert_eq!(cursor_colour(&srv, 1), Some(0x11_22_33));

        // Ending `?2026l` exposes the new live cursor colour.
        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?2026l");
        assert_eq!(cursor_colour(&srv, 1), Some(0xaa_bb_cc));
    }

    #[test]
    fn synchronized_output_holds_window_offset() {
        let (mut srv, sid, pid) = server_with_pane();
        // Shrink the client viewport below the 80x23 window so `window_offset`
        // tracks the active pane's cursor.
        let att = srv.clients.get_mut(&1).unwrap().att.as_mut().unwrap();
        att.cols = 40;
        att.rows = 12;
        assert!(srv.windows[&srv.sessions[&sid].current_window().unwrap()].cols > 40);

        // Empty panes start with the cursor hidden; show it so `window_offset`
        // follows its position.
        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?25h");

        // Cursor starts at (0, 0) -> offset (0, 0).
        let att = srv.clients[&1].att.as_ref().unwrap();
        assert_eq!(window_offset(&srv, att), (0, 0));

        // During `?2026h`, moving the live cursor to (row 20, col 70) must not
        // shift `window_offset` away from the held screen's cursor.
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?2026h\x1b[20;70H");
        assert_eq!(srv.panes[&pid].emu.screen().cursor_position(), (19, 69));
        let att = srv.clients[&1].att.as_ref().unwrap();
        assert_eq!(window_offset(&srv, att), (0, 0));

        // Ending `?2026l` shifts the viewport to follow the live cursor.
        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?2026l");
        let att = srv.clients[&1].att.as_ref().unwrap();
        let shifted = window_offset(&srv, att);
        assert!(
            shifted.0 > 0 && shifted.1 > 0,
            "expected non-zero offset after ?2026l, got {shifted:?}"
        );

        // During a second `?2026h`, hiding the cursor on the live screen must
        // keep the held screen's offset rather than snapping back to (0, 0).
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?2026h\x1b[?25l");
        assert!(srv.panes[&pid].emu.screen().hide_cursor());
        let att = srv.clients[&1].att.as_ref().unwrap();
        assert_eq!(window_offset(&srv, att), shifted);

        // Ending `?2026l` exposes the hidden cursor and resets the offset.
        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?2026l");
        let att = srv.clients[&1].att.as_ref().unwrap();
        assert_eq!(window_offset(&srv, att), (0, 0));
    }
}
