//! Synchronized output (DEC mode 2026): a program brackets a redraw in
//! `CSI ? 2026 h` … `CSI ? 2026 l`, and its pane goes on showing what it
//! showed at the `h` until the `l`, so a half-drawn frame never reaches the
//! terminal, as tmux 3.8's screen_write_start_sync / _stop_sync hold a
//! pane's redraw. tmux also ends a hold on any full redraw of the pane
//! (screen-redraw.c); tmxr holds through those until the `l` or the
//! timeout.

use std::num::NonZeroU16;
use std::time::{
    Duration,
    Instant,
};

/// The longest a program holds its pane's redraw without a `CSI ? 2026 l`,
/// from its last `CSI ? 2026 h`, as tmux's `sync_timer`.
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(1);

/// DECSCUSR's largest `Ps`, a steady bar.
pub(crate) const MAX_DECSCUSR: u8 = 6;

/// The screen as it was when its program began holding the redraw: the
/// cells in view, the hyperlinks they name and the cursor.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Frame {
    cols: u16,
    cells: Vec<Option<vt1k::Cell>>,
    links: Vec<(NonZeroU16, vt1k::Hyperlink)>,
    cursor: (u16, u16),
    hide_cursor: bool,
    cursor_style: u8,
    cursor_colour: Option<u32>,
}

impl Frame {
    /// What `screen` shows now, its cursor `cursor_colour`.
    pub(crate) fn of(screen: &vt1k::Screen, cursor_colour: Option<u32>) -> Self {
        let (rows, cols) = crate::screen_size(screen);
        let cells: Vec<Option<vt1k::Cell>> = (0..rows)
            .flat_map(|row| (0..cols).map(move |col| screen.cell(row, col).cloned()))
            .collect();
        let mut links: Vec<(NonZeroU16, vt1k::Hyperlink)> = Vec::new();
        for id in cells.iter().flatten().filter_map(vt1k::Cell::hyperlink_id) {
            if links.iter().all(|(seen, _)| *seen != id)
                && let Some(link) = screen.hyperlink(id)
            {
                links.push((id, link.clone()));
            }
        }
        Self {
            cols,
            cells,
            links,
            cursor: screen.cursor_position(),
            hide_cursor: screen.hide_cursor(),
            cursor_style: screen.cursor_style().decscusr(),
            cursor_colour,
        }
    }

    /// It is a frame [`Frame::of`] makes of a screen `rows` by `cols`: a
    /// cell for each place, the cursor on it (a column up to its width,
    /// where a character just went into the last), each link named once,
    /// and a cursor shape and colour a program can set.
    pub(crate) fn check(&self, rows: u16, cols: u16) -> Result<(), &'static str> {
        if self.cols != cols || self.cells.len() != usize::from(rows) * usize::from(cols) {
            return Err("the held frame is not the screen's size");
        }
        if self.cells.iter().any(Option::is_none) {
            return Err("the held frame is missing a cell");
        }
        // As vt1k refuses one in a screen's row.
        for row in self.cells.chunks(usize::from(cols)) {
            let mut after_wide = false;
            for cell in row.iter().map(Option::as_ref) {
                if cell.is_some_and(vt1k::Cell::is_wide_continuation) && !after_wide {
                    return Err("the held frame has a wide character's second half alone");
                }
                after_wide = cell.is_some_and(vt1k::Cell::is_wide);
            }
        }
        if self.cursor.0 >= rows || self.cursor.1 > cols {
            return Err("the held frame's cursor is off it");
        }
        let mut ids = std::collections::BTreeSet::new();
        if !self.links.iter().all(|(id, _)| ids.insert(id)) {
            return Err("the held frame names a link twice");
        }
        if self.cursor_style > MAX_DECSCUSR {
            return Err("the held frame's cursor shape is none DECSCUSR sets");
        }
        if self
            .cursor_colour
            .is_some_and(|rgb| rgb > crate::palette::MAX_RGB)
        {
            return Err("the held frame's cursor colour is not RGB");
        }
        Ok(())
    }
}

/// A hold in progress: the frame shown, and when it ends without a
/// `CSI ? 2026 l`.
#[derive(Debug)]
pub(crate) struct Hold {
    pub(crate) frame: Frame,
    pub(crate) until: Instant,
}

/// What a pane shows: its screen as it is, or the frame its program holds.
#[derive(Clone, Copy)]
pub enum Shown<'a> {
    Live(&'a crate::Emulator),
    Held(&'a Frame),
}

impl<'a> Shown<'a> {
    /// The cell at `(row, col)`, as [`vt1k::Screen::cell`].
    pub fn cell(self, row: u16, col: u16) -> Option<&'a vt1k::Cell> {
        match self {
            Self::Live(emu) => emu.screen().cell(row, col),
            Self::Held(frame) => {
                if col >= frame.cols {
                    return None;
                }
                let at = usize::from(row) * usize::from(frame.cols) + usize::from(col);
                frame.cells.get(at)?.as_ref()
            }
        }
    }

    /// The hyperlink a cell's [`vt1k::Cell::hyperlink_id`] names.
    pub fn hyperlink(self, id: NonZeroU16) -> Option<&'a vt1k::Hyperlink> {
        match self {
            Self::Live(emu) => emu.screen().hyperlink(id),
            Self::Held(frame) => frame
                .links
                .iter()
                .find(|(seen, _)| *seen == id)
                .map(|(_, link)| link),
        }
    }

    /// The cursor's row and column.
    pub fn cursor_position(self) -> (u16, u16) {
        match self {
            Self::Live(emu) => emu.screen().cursor_position(),
            Self::Held(frame) => frame.cursor,
        }
    }

    pub fn hide_cursor(self) -> bool {
        match self {
            Self::Live(emu) => emu.screen().hide_cursor(),
            Self::Held(frame) => frame.hide_cursor,
        }
    }

    /// The cursor shape the program asked for, as DECSCUSR's `Ps`.
    pub fn cursor_style(self) -> u8 {
        match self {
            Self::Live(emu) => emu.cursor_style(),
            Self::Held(frame) => frame.cursor_style,
        }
    }

    /// The cursor's colour the program set, as RGB.
    pub fn cursor_colour(self) -> Option<u32> {
        match self {
            Self::Live(emu) => emu.cursor_colour(),
            Self::Held(frame) => frame.cursor_colour,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of a screen with a link, its cursor moved, and a colour.
    fn frame() -> (Frame, u16, u16) {
        let mut e = crate::Emulator::new(3, 10, 0);
        e.process(
            b"\x1b]8;;https://a.example\x1b\\link\x1b]8;;\x1b\\\x1b[3;1H\xe6\x97\xa5\x1b[2;4H",
        );
        let (rows, cols) = crate::screen_size(e.screen());
        (Frame::of(e.screen(), Some(0x10_2030)), rows, cols)
    }

    /// Each of a held frame's checks, against the size of the screen it
    /// was made of.
    #[test]
    fn a_frame_no_screen_gives_is_refused() {
        let (good, rows, cols) = frame();
        assert_eq!(good.check(rows, cols), Ok(()));
        let wide = good.cells[20].as_ref().zip(good.cells[21].as_ref());
        assert!(wide.is_some_and(|(a, b)| a.is_wide() && b.is_wide_continuation()));
        type Break = (fn(&mut Frame), &'static str);
        let breaks: &[Break] = &[
            (|f| f.cursor.0 = 3, "the held frame's cursor is off it"),
            (|f| f.cursor.1 = 11, "the held frame's cursor is off it"),
            (
                |f| f.links.push(f.links[0].clone()),
                "the held frame names a link twice",
            ),
            (
                |f| f.cursor_style = MAX_DECSCUSR + 1,
                "the held frame's cursor shape is none DECSCUSR sets",
            ),
            (
                |f| f.cursor_colour = Some(crate::palette::MAX_RGB + 1),
                "the held frame's cursor colour is not RGB",
            ),
            (
                |f| f.cells.truncate(f.cells.len() - 1),
                "the held frame is not the screen's size",
            ),
            (|f| f.cols -= 1, "the held frame is not the screen's size"),
            (|f| f.cells[0] = None, "the held frame is missing a cell"),
            (
                |f| f.cells[20] = f.cells[22].clone(),
                "the held frame has a wide character's second half alone",
            ),
        ];
        for &(change, why) in breaks {
            let mut f = good.clone();
            change(&mut f);
            assert_eq!(f.check(rows, cols), Err(why));
        }
    }
}
