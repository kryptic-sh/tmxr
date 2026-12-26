//! tmux's pane scrollbars (`pane-scrollbars`, tmux 3.5–3.8): with `on`, a
//! column `width` cells wide reserved beside the pane with `pad` blank cells
//! between them (`layout_fix_panes`); with `modal` (in copy/view mode) or
//! `auto-hide` (always), an overlay drawn over the pane's edge while
//! scrolling or hovering and hidden after `pane-scrollbars-timeout` ms.

use std::time::Instant;

use hjkl_layout::LayoutRect;
use ratatui::buffer::Buffer;
use ratatui::style::Style;
use tmxr_command::MouseLocation;
use tmxr_config::{
    ScrollbarPosition,
    Scrollbars,
};

use crate::model::{
    Pane,
    PaneId,
};
use crate::server::Server;

/// A pane's scrollbar: its side, width, padding, and whether it overlays the
/// pane's own cells (`modal`, `auto-hide`) rather than reserving columns (`on`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub left: bool,
    pub width: u16,
    pub pad: u16,
    pub overlay: bool,
}

/// The most a bar's `width=` or `pad=` counts: wider than any terminal, so
/// a wider one draws the same, and small enough that the two with a pane's
/// place on screen add up within a `u16`.
const MOST: u16 = u16::MAX / 4;

/// `width=` and `pad=` from `pane-scrollbars-style`: 1 and 0 when not
/// given, and never a width under 1, as tmux's.
pub fn size(style: &str) -> (u16, u16) {
    let (mut width, mut pad) = (1, 0);
    for item in style.split([',', ' ']) {
        if let Some(n) = item
            .strip_prefix("width=")
            .and_then(|n| n.parse::<u16>().ok())
        {
            width = n.clamp(1, MOST);
        } else if let Some(n) = item
            .strip_prefix("pad=")
            .and_then(|n| n.parse::<u16>().ok())
        {
            pad = n.min(MOST);
        }
    }
    (width, pad)
}

/// The bar `pane` reserves columns for (`window_pane_scrollbar_reserve` in
/// tmux 3.8): only `on`, never while its program uses the alternate screen.
pub fn reserve(srv: &Server, pane: PaneId) -> Option<Bar> {
    let p = srv.panes.get(&pane)?;
    let options = srv.pane_options(pane);
    if options.pane_scrollbars != Scrollbars::On || p.emu.screen().alternate_screen() {
        return None;
    }
    let (width, pad) = size(&options.pane_scrollbars_style);
    Some(Bar {
        left: options.pane_scrollbars_position == ScrollbarPosition::Left,
        width,
        pad,
        overlay: false,
    })
}

/// The overlay bar `pane` can show when scrolled or hovered: `modal` while
/// in copy/view mode, or `auto-hide` outside the alternate screen.
pub fn overlay_bar(srv: &Server, pane: PaneId) -> Option<Bar> {
    let p = srv.panes.get(&pane)?;
    let options = srv.pane_options(pane);
    let eligible = match options.pane_scrollbars {
        Scrollbars::Modal => p.copy.is_some(),
        Scrollbars::AutoHide => true,
        Scrollbars::Off | Scrollbars::On => false,
    };
    if !eligible || p.emu.screen().alternate_screen() {
        return None;
    }
    let (width, pad) = size(&options.pane_scrollbars_style);
    Some(Bar {
        left: options.pane_scrollbars_position == ScrollbarPosition::Left,
        width,
        pad,
        overlay: true,
    })
}

/// The bar `pane` currently shows, if any (tmux 3.8's
/// `window_pane_show_scrollbar`): always with `on`, and for `modal` /
/// `auto-hide` only while its show timer is active.
pub fn bar(srv: &Server, pane: PaneId) -> Option<Bar> {
    if let Some(b) = reserve(srv, pane) {
        return Some(b);
    }
    let b = overlay_bar(srv, pane)?;
    let p = srv.panes.get(&pane)?;
    p.scrollbar_shown_until
        .is_some_and(|t| t > Instant::now())
        .then_some(b)
}

/// The bar's leftmost column in window cells, given the pane's content rect `r`.
fn bar_x(r: LayoutRect, b: Bar) -> Option<u16> {
    if b.overlay {
        if b.left {
            Some(r.x)
        } else {
            Some(r.x + r.w.saturating_sub(b.width))
        }
    } else if b.left {
        r.x.checked_sub(b.pad + b.width)
    } else {
        Some(r.x + r.w + b.pad)
    }
}

/// Whether window cell `(col, row)` hovers over `pane`'s overlay scrollbar
/// region (so motion reports should reveal it).
pub fn hover_hit(srv: &Server, pane: PaneId, col: u16, row: u16) -> bool {
    let (Some(b), Some(p)) = (overlay_bar(srv, pane), srv.panes.get(&pane)) else {
        return false;
    };
    let r = p.rect;
    let Some(x) = bar_x(r, b) else {
        return false;
    };
    let bar_w = b.width.min(r.w);
    col >= x && col < x + bar_w && row >= r.y && row < r.y + r.h
}

/// What a pane's program gets of its layout `cell` beside `bar`: tmux's
/// `layout_fix_panes`, which keeps the pane at least a column wide.
pub fn content(cell: LayoutRect, bar: Option<Bar>) -> LayoutRect {
    let Some(b) = bar else {
        return cell;
    };
    let mut r = cell;
    let side = b.width + b.pad;
    if b.left {
        if cell.w <= b.width {
            r.x = cell.x + cell.w.saturating_sub(1);
            r.w = 1;
        } else {
            r.w = cell.w.saturating_sub(side).max(1);
            r.x = cell.x + cell.w - r.w;
        }
    } else if cell.w <= side {
        r.w = 1;
    } else {
        r.w = cell.w - side;
    }
    r
}

/// The slider in a bar `height` rows high: its top row and its rows (tmux's
/// `screen_redraw_draw_pane_scrollbar`). Outside copy mode it sits at the
/// bottom, as tall as the screen's share of screen and history; in copy
/// mode it follows the view.
pub fn slider(p: &Pane, height: u16) -> (u16, u16) {
    let h = f64::from(height);
    let (top, rows) = match &p.copy {
        None => {
            let total = h + p.emu.history_size() as f64;
            let rows = (h * (h / total)) as u16;
            (height.saturating_sub(rows), rows)
        }
        Some(cm) => {
            let history = cm.lines.len().saturating_sub(usize::from(cm.rows)) as f64;
            let total = history + h;
            let rows = (h * (h / total)) as u16;
            let top = ((h + 1.0) * (cm.top as f64 / total)) as u16;
            (top, rows)
        }
    };
    let rows = rows.max(1);
    let top = if top >= height {
        height.saturating_sub(1)
    } else {
        top
    };
    (top, rows)
}

/// Where in `pane`'s bar the window cell `(col, row)` is (tmux's
/// `server_client_check_mouse_in_pane`): above the slider, on it (with the
/// row it was grabbed at, counted from the slider's top) or below it.
/// `None` outside the bar, its padding included.
pub fn hit(srv: &Server, pane: PaneId, col: u16, row: u16) -> Option<(MouseLocation, u16)> {
    let b = bar(srv, pane)?;
    let p = srv.panes.get(&pane)?;
    let r = p.rect;
    let x = bar_x(r, b)?;
    let bar_w = if b.overlay { b.width.min(r.w) } else { b.width };
    if col < x || col >= x + bar_w || row < r.y || row >= r.y + r.h {
        return None;
    }
    let (top, rows) = slider(p, r.h);
    let at = row - r.y;
    Some(if at < top {
        (MouseLocation::ScrollbarUp, 0)
    } else if at < top + rows {
        (MouseLocation::ScrollbarSlider, at - top)
    } else {
        (MouseLocation::ScrollbarDown, 0)
    })
}

/// Draw `pane`'s bar beside it (when reserved) or over its edge (when
/// overlay) in `buf`, which is in window cells: the bar in `style`, the
/// slider with its colours swapped, the padding blank.
pub fn draw(srv: &Server, pane: PaneId, buf: &mut Buffer, style: Style) {
    let (Some(b), Some(p)) = (bar(srv, pane), srv.panes.get(&pane)) else {
        return;
    };
    draw_bar(p.rect, b, slider(p, p.rect.h), buf, style);
}

fn draw_bar(r: LayoutRect, b: Bar, (top, rows): (u16, u16), buf: &mut Buffer, style: Style) {
    let slider_style = Style {
        fg: style.bg,
        bg: style.fg,
        ..style
    };
    if b.overlay {
        if b.left {
            let total = (b.width + b.pad).min(r.w);
            for i in 0..total {
                let pad = i >= b.width;
                for j in 0..r.h {
                    let Some(cell) = buf.cell_mut((r.x + i, r.y + j)) else {
                        continue;
                    };
                    cell.reset();
                    if !pad {
                        let on_slider = j >= top && j < top + rows;
                        cell.set_style(if on_slider { slider_style } else { style });
                    }
                }
            }
        } else {
            let end = r.x + r.w;
            let bar_start = r.x + r.w.saturating_sub(b.width);
            let pad_start = bar_start.saturating_sub(b.pad).max(r.x);
            for col in pad_start..end {
                let pad = col < bar_start;
                for j in 0..r.h {
                    let Some(cell) = buf.cell_mut((col, r.y + j)) else {
                        continue;
                    };
                    cell.reset();
                    if !pad {
                        let on_slider = j >= top && j < top + rows;
                        cell.set_style(if on_slider { slider_style } else { style });
                    }
                }
            }
        }
        return;
    }
    let x0 = if b.left {
        r.x.saturating_sub(b.width + b.pad)
    } else {
        r.x + r.w
    };
    for i in 0..b.width + b.pad {
        let pad = if b.left { i >= b.width } else { i < b.pad };
        for j in 0..r.h {
            let Some(cell) = buf.cell_mut((x0 + i, r.y + j)) else {
                continue;
            };
            cell.reset();
            if !pad {
                let on_slider = j >= top && j < top + rows;
                cell.set_style(if on_slider { slider_style } else { style });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_style_gives_width_and_pad_as_tmuxs() {
        assert_eq!(size("bg=black,fg=white,width=1,pad=0"), (1, 0));
        assert_eq!(size("width=3,pad=2"), (3, 2));
        // Unset: 1 and 0; a width under 1 is 1.
        assert_eq!(size("bg=red"), (1, 0));
        assert_eq!(size("width=0"), (1, 0));
        assert_eq!(size("width=40000,pad=40000"), (MOST, MOST), "bounded");
    }

    #[test]
    fn a_pane_keeps_a_column_beside_its_bar() {
        let cell = LayoutRect::new(10, 0, 20, 5);
        let right = Bar {
            left: false,
            width: 2,
            pad: 1,
            overlay: false,
        };
        let left = Bar {
            left: true,
            ..right
        };
        assert_eq!(content(cell, None), cell);
        assert_eq!(content(cell, Some(right)), LayoutRect::new(10, 0, 17, 5));
        assert_eq!(content(cell, Some(left)), LayoutRect::new(13, 0, 17, 5));
        // Too narrow for the bar: one column, as tmux's PANE_MINIMUM.
        let narrow = LayoutRect::new(10, 0, 2, 5);
        assert_eq!(content(narrow, Some(right)), LayoutRect::new(10, 0, 1, 5));
        assert_eq!(content(narrow, Some(left)), LayoutRect::new(11, 0, 1, 5));
    }

    #[test]
    fn overlay_bar_draws_inside_the_pane_rect() {
        use ratatui::layout::Rect;
        use ratatui::style::Color;

        let style = Style::default().fg(Color::Green).bg(Color::Red);
        let r = LayoutRect::new(0, 0, 10, 4);

        // Right overlay: cols 0..7 untouched, col 7 pad (blank), cols 8..10 bar.
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        for y in 0..4 {
            buf.set_string(0, y, "0123456789", Style::default());
        }
        let right = Bar {
            left: false,
            width: 2,
            pad: 1,
            overlay: true,
        };
        assert_eq!(bar_x(r, right), Some(8));
        draw_bar(r, right, (2, 2), &mut buf, style);
        assert_eq!(buf[(6, 0)].symbol(), "6");
        assert_eq!(buf[(7, 0)].symbol(), " ");
        assert_eq!(
            (buf[(7, 0)].fg, buf[(7, 0)].bg),
            (Color::Reset, Color::Reset)
        );
        assert_eq!((buf[(8, 0)].fg, buf[(8, 0)].bg), (Color::Green, Color::Red));
        assert_eq!((buf[(9, 0)].fg, buf[(9, 0)].bg), (Color::Green, Color::Red));
        assert_eq!((buf[(8, 2)].fg, buf[(8, 2)].bg), (Color::Red, Color::Green));
        assert_eq!((buf[(9, 3)].fg, buf[(9, 3)].bg), (Color::Red, Color::Green));

        // Left overlay: cols 0..2 bar, col 2 pad (blank), cols 3..10 untouched.
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        for y in 0..4 {
            buf.set_string(0, y, "0123456789", Style::default());
        }
        let left = Bar {
            left: true,
            ..right
        };
        assert_eq!(bar_x(r, left), Some(0));
        draw_bar(r, left, (0, 1), &mut buf, style);
        assert_eq!((buf[(0, 0)].fg, buf[(0, 0)].bg), (Color::Red, Color::Green));
        assert_eq!((buf[(1, 1)].fg, buf[(1, 1)].bg), (Color::Green, Color::Red));
        assert_eq!(buf[(2, 0)].symbol(), " ");
        assert_eq!(
            (buf[(2, 0)].fg, buf[(2, 0)].bg),
            (Color::Reset, Color::Reset)
        );
        assert_eq!(buf[(3, 0)].symbol(), "3");
    }

    #[test]
    fn narrow_overlay_bar_clamps_to_the_pane_rect() {
        use ratatui::layout::Rect;
        use ratatui::style::Color;

        let style = Style::default().fg(Color::Green).bg(Color::Red);

        // r.w = 2 < width + pad (2 + 1 = 3): bar fills the 2 cols, pad clipped,
        // neighbouring columns outside r untouched.
        let r = LayoutRect::new(2, 0, 2, 3);
        let right = Bar {
            left: false,
            width: 2,
            pad: 1,
            overlay: true,
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 3));
        for y in 0..3 {
            buf.set_string(0, y, "abcdef", Style::default());
        }
        assert_eq!(bar_x(r, right), Some(2));
        draw_bar(r, right, (1, 1), &mut buf, style);
        assert_eq!(buf[(1, 0)].symbol(), "b", "left of pane untouched");
        assert_eq!(buf[(4, 0)].symbol(), "e", "right of pane untouched");
        assert_eq!((buf[(2, 0)].fg, buf[(2, 0)].bg), (Color::Green, Color::Red));
        assert_eq!((buf[(3, 1)].fg, buf[(3, 1)].bg), (Color::Red, Color::Green));

        // r.w = 1 < width (3) on both right and left: bar clamps to 1 column.
        let tiny = LayoutRect::new(2, 0, 1, 2);
        for left_side in [false, true] {
            let b = Bar {
                left: left_side,
                width: 3,
                pad: 2,
                overlay: true,
            };
            let mut buf = Buffer::empty(Rect::new(0, 0, 5, 2));
            for y in 0..2 {
                buf.set_string(0, y, "abcde", Style::default());
            }
            assert_eq!(bar_x(tiny, b), Some(2));
            draw_bar(tiny, b, (0, 1), &mut buf, style);
            assert_eq!(buf[(1, 0)].symbol(), "b");
            assert_eq!(buf[(3, 0)].symbol(), "d");
            assert_eq!((buf[(2, 0)].fg, buf[(2, 0)].bg), (Color::Red, Color::Green));
            assert_eq!((buf[(2, 1)].fg, buf[(2, 1)].bg), (Color::Green, Color::Red));
        }
    }

    #[test]
    fn overlay_scrollbar_hover_show_and_hide_lifecycle() {
        use std::time::Duration;

        let (mut srv, _rx) = crate::server::testing::attached(false);
        let sid = srv
            .new_session(
                Some("sb".into()),
                std::path::PathBuf::from("/"),
                crate::model::Environment::default(),
                None,
                None,
                (80, 24),
            )
            .unwrap();
        srv.attach(1, sid);
        let pid = srv.active_pane_of_session(sid).unwrap();
        let rect = srv.panes[&pid].rect;

        // auto-hide: hidden initially, hover_hit only on rightmost column.
        srv.cfg.window.pane_scrollbars = Scrollbars::AutoHide;
        srv.cfg.window.pane_scrollbars_timeout = 500;
        assert!(bar(&srv, pid).is_none());
        assert!(hit(&srv, pid, rect.x + rect.w - 1, rect.y).is_none());
        assert!(hover_hit(&srv, pid, rect.x + rect.w - 1, rect.y));
        assert!(!hover_hit(&srv, pid, rect.x, rect.y));

        // show_scrollbar reveals bar(), hit(), and schedules next_scrollbar_hide().
        srv.show_scrollbar(pid);
        assert!(bar(&srv, pid).is_some_and(|b| b.overlay));
        assert!(hit(&srv, pid, rect.x + rect.w - 1, rect.y).is_some());
        assert!(srv.next_scrollbar_hide().is_some());

        // Expiring the deadline and running hide_due_scrollbars hides it again.
        srv.panes.get_mut(&pid).unwrap().scrollbar_shown_until =
            Some(Instant::now() - Duration::from_millis(1));
        srv.hide_due_scrollbars();
        assert!(bar(&srv, pid).is_none());
        assert!(srv.next_scrollbar_hide().is_none());

        // timeout == 0: show_scrollbar is a no-op and schedules no timer.
        srv.cfg.window.pane_scrollbars_timeout = 0;
        srv.show_scrollbar(pid);
        assert!(srv.panes[&pid].scrollbar_shown_until.is_none());
        assert!(srv.next_scrollbar_hide().is_none());

        // modal: only eligible while in copy mode.
        srv.cfg.window.pane_scrollbars = Scrollbars::Modal;
        srv.cfg.window.pane_scrollbars_timeout = 500;
        assert!(!hover_hit(&srv, pid, rect.x + rect.w - 1, rect.y));
        crate::copy::enter(&mut srv, pid, false);
        assert!(hover_hit(&srv, pid, rect.x + rect.w - 1, rect.y));
        srv.show_scrollbar(pid);
        assert!(bar(&srv, pid).is_some_and(|b| b.overlay));
        crate::copy::leave(&mut srv, pid);
        assert!(bar(&srv, pid).is_none());
        assert!(srv.panes[&pid].scrollbar_shown_until.is_none());
    }
}
