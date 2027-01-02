//! Mouse handling for an attached client, as tmux does it.
//!
//! Each event becomes a mouse key (`MouseDown1Pane`, `WheelUpPane`,
//! `MouseDragEnd1Pane`, …), looked up in the root table, or in the copy-mode
//! table for a pane in copy mode. Its commands run with the mouse as their
//! target: `-t =`, `send-keys -M` (pass the event to the pane's program),
//! `copy-mode -M` (select by dragging) and `resize-pane -M` (drag a border).
//! A pane event no bind claims goes to the pane's program, when it asked for
//! the mouse. The default binds in `defaults.toml` give tmux's behaviour.
//!
//! A drag those commands start then follows the mouse until the button is
//! released.
//!
//! With `mouse off` no key is bound: each event goes straight to the
//! program under it, and the client's terminal reports the mouse only
//! while the active pane's program asks for it ([`capture`]).

use std::time::{
    Duration,
    Instant,
};

use tmxr_command::{
    MouseAction,
    MouseKey,
    MouseLocation,
};
use ttyr::event::{
    KeyModifiers,
    MouseButton,
    MouseEvent,
    MouseEventKind,
};

use crate::cmds::Ctx;
use crate::layout::Dir;
use crate::model::{
    ClientId,
    PaneId,
    SessionId,
    WindowId,
};
use crate::server::Server;

/// An in-progress drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    /// Moving the border to the right of / below `pane`.
    Border {
        pane: PaneId,
        vertical: bool,
        at: u16,
    },
    /// Selecting text in `pane` in copy mode.
    Select { pane: PaneId },
    /// Dragging `pane`'s scrollbar slider, held `grab` rows below its top.
    Slider { pane: PaneId, grab: u16 },
}

/// A held mouse button: where it went down, and whether it has moved since,
/// which turns its release into `MouseDragEnd` and locates the drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    pub col: u16,
    pub row: u16,
    pub dragged: bool,
}

/// A press, and how many presses in a row it ends: one with the same
/// button and modifiers, on the same pane or other place, within
/// [`CLICK_TIME`] of the last counts on, wherever in it (tmux's
/// `click_button`, `click_loc` and `click_wp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Click {
    pub at: Instant,
    pub button: u8,
    pub mods: KeyModifiers,
    pub location: MouseLocation,
    pub pane: Option<PaneId>,
    pub count: u8,
    /// After a second click: where the `DoubleClick` goes, sent once
    /// `CLICK_TIME` passes with no third click.
    pub double: Option<MouseTarget>,
}

/// How soon a press must follow the last to count as a double or triple
/// click (tmux's fixed `KEYC_CLICK_TIMEOUT`).
const CLICK_TIME: Duration = Duration::from_millis(300);

/// What a mouse bind acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseTarget {
    pub event: MouseEvent,
    pub location: MouseLocation,
    /// Where the key happened: the event, or for a drag the press that
    /// started it.
    pub col: u16,
    pub row: u16,
    pub session: SessionId,
    /// The window under the mouse: its index and id.
    pub window: Option<(u32, WindowId)>,
    /// The pane under the mouse, or the one left of / above a border.
    pub pane: Option<PaneId>,
    /// The border under the mouse, as `resize-pane -M` would drag it.
    pub border: Option<Drag>,
    /// On a scrollbar's slider: how many rows below its top it was taken.
    pub grab: u16,
    /// Not for the pane's program (tmux's `ignore`): a `DoubleClick`.
    pub ignore: bool,
}

const MODS: KeyModifiers = KeyModifiers::CONTROL
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::SHIFT);

use crate::format_draw::Range;

pub fn handle(srv: &mut Server, id: ClientId, m: MouseEvent) {
    let Some(att) = srv.clients.get(&id).and_then(|c| c.att.as_ref()) else {
        return;
    };
    // An open menu takes every mouse event, as tmux's, whose overlay has
    // the keys before the `mouse` option is looked at.
    if matches!(att.overlay, Some(crate::overlay::Overlay::Menu(_))) {
        srv.menu_mouse(id, m);
        return;
    }
    // So does an open picker: a click picks a row or closes it, and
    // nothing reaches the panes under it. A press there is not where the
    // last one was, so the next press starts a new run of clicks.
    if matches!(att.overlay, Some(crate::overlay::Overlay::Picker(_))) {
        if matches!(m.kind, MouseEventKind::Down(_))
            && let Some(att) = srv.clients.get_mut(&id).and_then(|c| c.att.as_mut())
        {
            att.click = None;
        }
        srv.picker_mouse(id, m);
        return;
    }
    // An open popup takes every mouse event: events inside its inner content
    // area go to its program when it asked for the mouse, and nothing reaches
    // the panes beneath it.
    if matches!(att.overlay, Some(crate::overlay::Overlay::Popup(_))) {
        let session = att.session;
        if matches!(m.kind, MouseEventKind::Down(_))
            && let Some(att) = srv.clients.get_mut(&id).and_then(|c| c.att.as_mut())
        {
            att.click = None;
        }
        if !srv.client_read_only(id)
            && let Some(crate::overlay::Overlay::Popup(p)) = srv
                .clients
                .get_mut(&id)
                .and_then(|c| c.att.as_mut())
                .and_then(|a| a.overlay.as_mut())
            && p.mouse(&m)
        {
            touch_key_at(srv, id, session);
        }
        return;
    }
    let press = att.press;
    let session = att.session;
    if !srv.client_session_options(id).mouse {
        if pass_through(srv, id, m) {
            touch_key_at(srv, id, session);
        }
        return;
    }
    if follow_drag(srv, id, m) {
        touch_key_at(srv, id, session);
        return;
    }
    let here = (m.column, m.row);
    let (action, at) = match m.kind {
        MouseEventKind::Down(b) => {
            let Some(b) = button(b) else { return };
            set_press(
                srv,
                id,
                Some(Press {
                    col: m.column,
                    row: m.row,
                    dragged: false,
                }),
            );
            (MouseAction::Down(b), here)
        }
        MouseEventKind::Up(b) => {
            let Some(b) = button(b) else { return };
            set_press(srv, id, None);
            match press {
                Some(p) if p.dragged => (MouseAction::DragEnd(b), here),
                _ => (MouseAction::Up(b), here),
            }
        }
        MouseEventKind::Drag(b) => {
            let Some(b) = button(b) else { return };
            let p = press.unwrap_or(Press {
                col: m.column,
                row: m.row,
                dragged: false,
            });
            set_press(srv, id, Some(Press { dragged: true, ..p }));
            (MouseAction::Drag(b), (p.col, p.row))
        }
        MouseEventKind::ScrollUp => (MouseAction::WheelUp, here),
        MouseEventKind::ScrollDown => (MouseAction::WheelDown, here),
        MouseEventKind::Moved => (MouseAction::Move, here),
        // tmux has no wheel key for the wheel sideways: it is buttons 6
        // and 7, a press with no release (server_client_check_mouse), which
        // counts toward a double click as any press does.
        MouseEventKind::ScrollLeft => (MouseAction::Down(6), here),
        MouseEventKind::ScrollRight => (MouseAction::Down(7), here),
        // A kind of event tmux has no key for.
        _ => return,
    };
    let Some(target) = locate(srv, id, m, at) else {
        return;
    };
    if matches!(m.kind, MouseEventKind::Moved)
        && matches!(
            target.location,
            MouseLocation::Pane
                | MouseLocation::ScrollbarUp
                | MouseLocation::ScrollbarSlider
                | MouseLocation::ScrollbarDown
        )
        && let Some(pane) = target.pane
        && crate::scrollbar::hover_hit(srv, pane, target.col, target.row)
    {
        srv.show_scrollbar(pane);
    }
    // A press counts toward a double click where it lands.
    let action = match action {
        MouseAction::Down(b) => count_click(srv, id, &target, b),
        other => other,
    };
    if matches!(action, MouseAction::SecondClick(_))
        && let Some(click) = srv
            .clients
            .get_mut(&id)
            .and_then(|c| c.att.as_mut())
            .and_then(|a| a.click.as_mut())
    {
        click.double = Some(target);
    }
    if dispatch(srv, id, action, target) {
        touch_key_at(srv, id, session);
    }
    // A drag a bind just started takes this event as its first motion.
    if matches!(action, MouseAction::Drag(_)) {
        follow_drag(srv, id, m);
    }
}

/// Record that client `id`'s handled input arrived on `session` for
/// `assume-paste-time`; a read-only client's is not counted.
fn touch_key_at(srv: &mut Server, id: ClientId, session: SessionId) {
    if !srv.client_read_only(id)
        && let Some(s) = srv.sessions.get_mut(&session)
    {
        s.key_at = Some(Instant::now());
    }
}

/// With `mouse` off nothing is bound to the mouse: each event goes to the
/// program in the pane under it, as tmux's server_client_key_callback
/// forwards mouse keys when the option is off. As its input_key_mouse, one
/// off every pane (on the status line, a border or a scrollbar), on a pane
/// in copy mode, or for a program that did not ask for the mouse goes
/// nowhere. On a pane showing the clock a press ends the clock, as any key
/// does (tmux's window_clock_key), and goes no further. Returns whether the
/// event was consumed.
fn pass_through(srv: &mut Server, id: ClientId, m: MouseEvent) -> bool {
    let press = srv
        .clients
        .get(&id)
        .and_then(|c| c.att.as_ref())
        .and_then(|a| a.press);
    let here = (m.column, m.row);
    let at = match m.kind {
        MouseEventKind::Down(b) => {
            if button(b).is_none() {
                return false;
            }
            set_press(
                srv,
                id,
                Some(Press {
                    col: m.column,
                    row: m.row,
                    dragged: false,
                }),
            );
            here
        }
        MouseEventKind::Up(b) => {
            if button(b).is_none() {
                return false;
            }
            set_press(srv, id, None);
            here
        }
        MouseEventKind::Drag(b) => {
            if button(b).is_none() {
                return false;
            }
            let p = press.unwrap_or(Press {
                col: m.column,
                row: m.row,
                dragged: false,
            });
            set_press(srv, id, Some(Press { dragged: true, ..p }));
            (p.col, p.row)
        }
        _ => here,
    };
    if srv.client_read_only(id) {
        return false;
    }
    let Some(target) = locate(srv, id, m, at) else {
        return false;
    };
    if target.location != MouseLocation::Pane {
        return false;
    }
    // Copy mode takes no mouse key (tmux's has no `.key`); the clock's is
    // [`forward`]'s to give.
    let in_copy = |p: PaneId| srv.panes.get(&p).is_some_and(|p| p.copy.is_some());
    if target.pane.is_none_or(in_copy) {
        return false;
    }
    let ctx = Ctx {
        pane: target.pane,
        mouse: Some(target),
        ..srv.ctx_of(id)
    };
    forward_inner(srv, &ctx).unwrap_or(false)
}

/// Whether `pane` shows a mode (copy mode or the clock) over its program,
/// which then gets no mouse: tmux's window_pane_key gives the mode the key.
pub(crate) fn in_mode(srv: &Server, pane: PaneId) -> bool {
    srv.panes
        .get(&pane)
        .is_some_and(|p| p.copy.is_some() || p.clock)
}

/// Map a terminal emulator's mouse protocol mode to the client capture mode.
fn protocol_to_capture(mode: vt1k::MouseProtocolMode) -> tmxr_proto::MouseMode {
    match mode {
        vt1k::MouseProtocolMode::None => tmxr_proto::MouseMode::Off,
        vt1k::MouseProtocolMode::Press | vt1k::MouseProtocolMode::PressRelease => {
            tmxr_proto::MouseMode::Normal
        }
        vt1k::MouseProtocolMode::ButtonMotion => tmxr_proto::MouseMode::Button,
        vt1k::MouseProtocolMode::AnyMotion => tmxr_proto::MouseMode::Any,
    }
}

/// Which mouse events client `id`'s terminal should report, as tmux's
/// server_client_reset_state sets its mouse modes on every loop: every
/// motion with `mouse` on; with it off, the modes of what the client shows
/// on top — an open menu (tmux's menu screen asks for every motion), an open
/// popup whose program asked for the mouse, or else its active pane when the
/// program there asked for the mouse and no mode covers it. Any other overlay
/// asks for none.
pub fn capture(srv: &Server, id: ClientId) -> tmxr_proto::MouseMode {
    if srv.client_session_options(id).mouse {
        return tmxr_proto::MouseMode::Any;
    }
    let Some(att) = srv.clients.get(&id).and_then(|c| c.att.as_ref()) else {
        return tmxr_proto::MouseMode::Off;
    };
    match &att.overlay {
        Some(crate::overlay::Overlay::Menu(_)) => tmxr_proto::MouseMode::Any,
        Some(crate::overlay::Overlay::Popup(p)) if !p.exited => {
            protocol_to_capture(p.emu.screen().mouse_protocol_mode())
        }
        Some(_) => tmxr_proto::MouseMode::Off,
        None => srv
            .active_pane_of_session(att.session)
            .filter(|&p| !in_mode(srv, p))
            .and_then(|p| srv.panes.get(&p))
            .map_or(tmxr_proto::MouseMode::Off, |p| {
                protocol_to_capture(p.emu.screen().mouse_protocol_mode())
            }),
    }
}

/// Record a press of `button` at `target` and return its key: `Down`, or
/// the second or third press in a row; a fourth starts over.
fn count_click(srv: &mut Server, id: ClientId, target: &MouseTarget, button: u8) -> MouseAction {
    let Some(att) = srv.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
        return MouseAction::Down(button);
    };
    let now = Instant::now();
    let mods = target.event.modifiers & MODS;
    let count = match att.click {
        Some(c)
            if c.button == button
                && c.mods == mods
                && c.location == target.location
                && c.pane == target.pane
                && now.duration_since(c.at) <= CLICK_TIME
                && c.count < 3 =>
        {
            c.count + 1
        }
        _ => 1,
    };
    att.click = Some(Click {
        at: now,
        button,
        mods,
        location: target.location,
        pane: target.pane,
        count,
        double: None,
    });
    match count {
        2 => MouseAction::SecondClick(button),
        3 => MouseAction::TripleClick(button),
        _ => MouseAction::Down(button),
    }
}

/// When the next pending `DoubleClick` is due, for the server loop to wake.
pub fn next_double_click(srv: &Server) -> Option<Instant> {
    srv.clients
        .values()
        .filter_map(|c| c.att.as_ref()?.click.as_ref())
        .filter(|c| c.double.is_some())
        .map(|c| c.at + CLICK_TIME)
        .min()
}

/// Send each `DoubleClick` whose second click no third followed in time,
/// as tmux's click timer does.
pub fn fire_double_clicks(srv: &mut Server) {
    let now = Instant::now();
    let due: Vec<(ClientId, u8, MouseTarget)> = srv
        .clients
        .values_mut()
        .filter_map(|c| {
            let click = c.att.as_mut()?.click.as_mut()?;
            if now.duration_since(click.at) < CLICK_TIME {
                return None;
            }
            Some((c.id, click.button, click.double.take()?))
        })
        .collect();
    for (id, b, target) in due {
        // With `mouse` turned off since the second click, tmux forwards
        // the DoubleClick to the pane, which ignores it.
        if !srv.client_session_options(id).mouse {
            continue;
        }
        // The pane's program had the second press already: `send-keys -M`
        // passes this one nowhere, as tmux's ignored DoubleClick event.
        let target = MouseTarget {
            ignore: true,
            ..target
        };
        dispatch(srv, id, MouseAction::DoubleClick(b), target);
    }
}

/// Whether `m` is the wheel, a motion, or a button tmxr has a number for
/// ([`button`]). The server drops any other before it counts as input.
pub(crate) fn numbered(m: &MouseEvent) -> bool {
    match m.kind {
        MouseEventKind::Down(b) | MouseEventKind::Up(b) | MouseEventKind::Drag(b) => {
            button(b).is_some()
        }
        _ => true,
    }
}

/// tmux's button numbers: 1 left, 2 middle, 3 right, 8 back, 9 forward.
fn button(b: MouseButton) -> Option<u8> {
    match b {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(3),
        MouseButton::Back => Some(8),
        MouseButton::Forward => Some(9),
        _ => None,
    }
}

/// Run the bind for `action` at `target`, or pass a pane event nothing binds
/// to the pane's program. Returns whether the event was handled.
fn dispatch(srv: &mut Server, id: ClientId, action: MouseAction, target: MouseTarget) -> bool {
    let in_copy = target
        .pane
        .and_then(|p| srv.panes.get(&p))
        .is_some_and(|p| p.copy.is_some());
    let on_pane = target.location == MouseLocation::Pane;
    let table = match target.pane {
        Some(p) if on_pane && in_copy => srv.copy_table(p),
        _ => "root",
    };
    let key = MouseKey {
        action,
        location: target.location,
        mods: target.event.modifiers & MODS,
    };
    let ctx = Ctx {
        pane: target
            .pane
            .or_else(|| srv.active_pane_of_session(target.session)),
        mouse: Some(target),
        ..srv.ctx_of(id)
    };
    // Not bound in copy mode's table, the root table's bind runs, as tmux's
    // server_client_key_callback tries the root table after a mode's.
    let key = key.into();
    let bind = srv
        .keys
        .get(table, &key)
        .or_else(|| srv.keys.get("root", &key).filter(|_| table != "root"))
        .cloned();
    match bind {
        Some(b) => {
            srv.run_bind_ctx(id, &ctx, &b.cmd);
            true
        }
        None if on_pane && !in_copy && !srv.client_read_only(id) => {
            forward_inner(srv, &ctx).unwrap_or(false)
        }
        None => false,
    }
}

/// Where the mouse is, as a bind sees it; `None` off every pane, border and
/// status line.
fn locate(
    srv: &Server,
    id: ClientId,
    event: MouseEvent,
    (col, row): (u16, u16),
) -> Option<MouseTarget> {
    let att = srv.clients.get(&id)?.att.as_ref()?;
    let session = att.session;
    let mut t = MouseTarget {
        event,
        location: MouseLocation::Status,
        col,
        row,
        session,
        window: None,
        pane: None,
        border: None,
        grab: 0,
        ignore: false,
    };
    let sess = srv.sessions.get(&session)?;
    let lines = srv.status_rows(session);
    let top = srv.window_top(session);
    let on_status = if srv.status_at_top(session) {
        row < lines
    } else {
        row >= att.rows.saturating_sub(lines)
    };
    if lines > 0 && on_status {
        // The first line's ranges only: the lines after it are drawn from
        // status-format, whose ranges tmxr does not keep.
        let first = if srv.status_at_top(session) {
            0
        } else {
            att.rows.saturating_sub(lines)
        };
        let (location, range) = if row == first {
            att.status_ranges.at(col)
        } else {
            (MouseLocation::StatusDefault, None)
        };
        t.location = location;
        // A range's target, as tmux's server_client_check_mouse sets it: a
        // pane or session that is gone makes the click nothing.
        match range {
            Some(Range::Window(i)) => t.window = sess.windows.get(i).map(|w| (*i, *w)),
            Some(Range::Pane(p)) => {
                srv.panes.get(p)?;
                t.pane = Some(*p);
            }
            Some(Range::Session(s)) => {
                srv.sessions.get(s)?;
                t.session = *s;
            }
            _ => {}
        }
        return Some(t);
    }
    let wid = sess.current_window()?;
    t.window = Some((sess.current, wid));
    // In window cells: the view may be panned across a larger window.
    let (ox, oy) = crate::render::window_offset(srv, att);
    let (col, row) = (col + ox, row - top + oy);
    (t.col, t.row) = (col, row);
    let rects = srv.pane_cells(wid);
    if let Some((pane, _)) = rects
        .iter()
        .find(|(_, r)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h)
    {
        t.pane = Some(*pane);
        t.location = match crate::scrollbar::hit(srv, *pane, col, row) {
            Some((location, grab)) => {
                t.grab = grab;
                location
            }
            None => MouseLocation::Pane,
        };
        return Some(t);
    }
    let border = border_at(&rects, col, row)?;
    t.location = MouseLocation::Border;
    t.border = Some(border);
    if let Drag::Border { pane, .. } = border {
        t.pane = Some(pane);
    }
    Some(t)
}

/// Move an in-progress drag with the mouse, ending it when the button is
/// released. Whether the event belonged to a drag.
fn follow_drag(srv: &mut Server, id: ClientId, m: MouseEvent) -> bool {
    let Some(drag) = srv
        .clients
        .get(&id)
        .and_then(|c| c.att.as_ref())
        .and_then(|a| a.drag)
    else {
        return false;
    };
    if srv.client_read_only(id) {
        return false;
    }
    // In window cells, as the drag's start was found.
    let (col, row) = window_cell(srv, id, m);
    match (drag, m.kind) {
        (Drag::Border { pane, vertical, at }, MouseEventKind::Drag(MouseButton::Left)) => {
            let now = if vertical { col } else { row };
            if now != at {
                let (dir, cells) = match (vertical, now > at) {
                    (true, true) => (Dir::Right, now - at),
                    (true, false) => (Dir::Left, at - now),
                    (false, true) => (Dir::Down, now - at),
                    (false, false) => (Dir::Up, at - now),
                };
                if let Some(wid) = srv.panes.get(&pane).map(|p| p.window) {
                    if let Some(w) = srv.windows.get_mut(&wid) {
                        let (c, r) = (w.cols, w.rows);
                        crate::layout::resize(&mut w.layout, pane, dir, cells, c, r);
                    }
                    srv.relayout(wid);
                }
                set_drag(
                    srv,
                    id,
                    Some(Drag::Border {
                        pane,
                        vertical,
                        at: now,
                    }),
                );
            }
        }
        (Drag::Slider { pane, grab }, MouseEventKind::Drag(MouseButton::Left)) => {
            scroll_to_slider(srv, pane, grab, row, false);
        }
        (Drag::Select { pane }, MouseEventKind::Drag(MouseButton::Left)) => {
            move_copy_cursor(srv, pane, col, row);
        }
        (Drag::Select { pane }, MouseEventKind::Up(MouseButton::Left)) => {
            set_drag(srv, id, None);
            set_press(srv, id, None);
            // The copy table's MouseDragEnd1Pane decides what the selection
            // is for (tmux-yank: copy it and leave copy mode).
            if let Some(target) = target_on(srv, id, m, pane, MouseLocation::Pane, (col, row)) {
                dispatch(srv, id, MouseAction::DragEnd(1), target);
            }
        }
        (drag, MouseEventKind::Up(b)) => {
            let Some(b) = button(b) else { return false };
            set_drag(srv, id, None);
            set_press(srv, id, None);
            // tmux ends every drag with a MouseDragEnd key where the button
            // was let go, except a slider's, which stays on the slider.
            let target = match drag {
                Drag::Slider { pane, .. } => {
                    target_on(srv, id, m, pane, MouseLocation::ScrollbarSlider, (col, row))
                }
                _ => locate(srv, id, m, (m.column, m.row)),
            };
            if let Some(target) = target {
                dispatch(srv, id, MouseAction::DragEnd(b), target);
            }
        }
        // Another button or the wheel during a drag: handled as usual.
        _ => return false,
    }
    true
}

/// Where client `id`'s mouse event `m` is in its window's cells: the view
/// may be panned across a larger window, below a status line at the top.
fn window_cell(srv: &Server, id: ClientId, m: MouseEvent) -> (u16, u16) {
    let (ox, oy, top) = srv
        .clients
        .get(&id)
        .and_then(|c| c.att.as_ref())
        .map_or((0, 0, 0), |a| {
            let (ox, oy) = crate::render::window_offset(srv, a);
            (ox, oy, srv.window_top(a.session))
        });
    (m.column + ox, m.row.saturating_sub(top) + oy)
}

/// A mouse key's target on `pane` at window cell `at`, as `location`.
fn target_on(
    srv: &Server,
    id: ClientId,
    event: MouseEvent,
    pane: PaneId,
    location: MouseLocation,
    (col, row): (u16, u16),
) -> Option<MouseTarget> {
    let session = srv.clients.get(&id)?.att.as_ref()?.session;
    let window = srv.panes.get(&pane)?.window;
    let index = srv.sessions.get(&session).and_then(|s| s.index_of(window));
    Some(MouseTarget {
        event,
        location,
        col,
        row,
        session,
        window: index.map(|i| (i, window)),
        pane: Some(pane),
        border: None,
        grab: 0,
        ignore: false,
    })
}

/// `send-keys -M`: pass the bind's mouse event to the program in the pane
/// under it, in the encoding that program asked for (nothing if it did not).
pub fn forward(srv: &mut Server, ctx: &Ctx) -> Result<(), String> {
    forward_inner(srv, ctx).map(|_| ())
}

fn forward_inner(srv: &mut Server, ctx: &Ctx) -> Result<bool, String> {
    let t = ctx.mouse.ok_or("send-keys -M needs a mouse event")?;
    let pane = t.pane.ok_or("no pane under the mouse")?;
    if t.ignore {
        return Ok(false);
    }
    // A pane showing the clock takes the event for itself, and ends; no
    // mode takes the mouse moving (tmux's window_pane_key drops it).
    let motion = t.event.kind == MouseEventKind::Moved;
    if srv.panes.get(&pane).is_some_and(|p| p.clock) {
        if !motion {
            srv.clock_takes_key(pane, ctx.client.is_some());
            return Ok(true);
        }
        return Ok(false);
    }
    // Where the event itself is, as tmux's input_key_mouse reports it: a
    // drag's key is located at its press, but its motion and release are
    // told where they happen. In window cells, as the pane's rect; events
    // outside the pane (including on a status bar) are dropped rather than
    // clamped, as tmux does.
    let (col, row) = match ctx.client {
        Some(id) => {
            if let Some(att) = srv.clients.get(&id).and_then(|c| c.att.as_ref()) {
                let lines = srv.status_rows(att.session);
                let on_status = if srv.status_at_top(att.session) {
                    t.event.row < lines
                } else {
                    t.event.row >= att.rows.saturating_sub(lines)
                };
                if lines > 0 && on_status {
                    return Ok(false);
                }
            }
            window_cell(srv, id, t.event)
        }
        None => (t.col, t.row),
    };
    let p = srv.panes.get_mut(&pane).ok_or("no pane under the mouse")?;
    if p.input_off {
        return Ok(false);
    }
    let r = p.rect;
    if col < r.x || col >= r.x + r.w || row < r.y || row >= r.y + r.h {
        return Ok(false);
    }
    let col = col - r.x;
    let row = row - r.y;
    let s = p.emu.screen();
    let bytes = tmxr_term::encode::encode_mouse(
        &t.event,
        col,
        row,
        s.mouse_protocol_mode(),
        s.mouse_protocol_encoding(),
    );
    if !bytes.is_empty() {
        let _ = p.pty.write(&bytes);
        return Ok(true);
    }
    Ok(false)
}

/// `copy-mode -M`: enter copy mode in the pane under the mouse and select
/// from where the drag started.
pub fn copy_mode_drag(srv: &mut Server, ctx: &Ctx) -> Result<(), String> {
    let t = ctx.mouse.ok_or("copy-mode -M needs a mouse event")?;
    let pane = t.pane.ok_or("no pane under the mouse")?;
    crate::copy::enter(srv, pane, false);
    start_selection(srv, ctx, pane, t);
    Ok(())
}

/// `copy-mode -S`: the scrollbar slider under the mouse follows it, the
/// pane in copy mode, until the button is let go (`-e`: leaving copy mode
/// at the bottom).
pub fn slider_drag(srv: &mut Server, ctx: &Ctx, exit: bool) -> Result<(), String> {
    let t = ctx.mouse.ok_or("copy-mode -S needs a mouse event")?;
    let pane = t.pane.ok_or("no pane under the mouse")?;
    let id = ctx.client.ok_or("no client")?;
    let (oy, top) = srv
        .clients
        .get(&id)
        .and_then(|c| c.att.as_ref())
        .map_or((0, 0), |a| {
            (
                crate::render::window_offset(srv, a).1,
                srv.window_top(a.session),
            )
        });
    crate::copy::enter(srv, pane, false);
    if let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut())
        && exit
    {
        cm.scroll_exit = true;
    }
    scroll_to_slider(
        srv,
        pane,
        t.grab,
        t.event.row.saturating_sub(top) + oy,
        exit,
    );
    set_drag(srv, id, Some(Drag::Slider { pane, grab: t.grab }));
    Ok(())
}

/// Move `pane`'s copy-mode view so its slider follows the mouse at window
/// row `my`, held `grab` rows below the slider's top: tmux 3.8's
/// `window_copy_scroll1`, the inverse of the slider's own formula. With
/// `exit`, reaching the bottom leaves copy mode.
fn scroll_to_slider(srv: &mut Server, pane: PaneId, grab: u16, my: u16, exit: bool) {
    let Some(p) = srv.panes.get_mut(&pane) else {
        return;
    };
    let (top, h) = (i32::from(p.rect.y), i32::from(p.rect.h));
    let (_, slider_h) = crate::scrollbar::slider(p, p.rect.h);
    let (my, grab, slider_h) = (i32::from(my), i32::from(grab), i32::from(slider_h));
    let new_y = if my <= top + grab {
        0
    } else if my - grab > top + h - slider_h {
        h - slider_h
    } else {
        my - top - grab
    };
    let Some(cm) = p.copy.as_mut() else {
        return;
    };
    let size = cm.lines.len().saturating_sub(usize::from(cm.rows));
    let offset =
        (f64::from(new_y.max(0)) * ((size as f64 + f64::from(h)) / f64::from(h.max(1)))) as usize;
    cm.top = offset.min(size);
    let rows = usize::from(cm.rows.max(1));
    cm.cy = cm.cy.clamp(cm.top, cm.top + rows - 1);
    // Not while a selection is made, as tmux 3.8's window_copy_scroll1.
    let at_bottom = cm.top == size && cm.anchor.is_none();
    let window = p.window;
    srv.mark_window_dirty(window);
    srv.show_scrollbar(pane);
    if exit && at_bottom {
        crate::copy::leave(srv, pane);
    }
}

/// `resize-pane -M`: drag the border under the mouse.
pub fn resize_drag(srv: &mut Server, ctx: &Ctx) -> Result<(), String> {
    let t = ctx.mouse.ok_or("resize-pane -M needs a mouse event")?;
    let border = t.border.ok_or("not on a border")?;
    let id = ctx.client.ok_or("no client")?;
    set_drag(srv, id, Some(border));
    Ok(())
}

/// `send-keys -X begin-selection` / `clear-selection` / `select-word` /
/// `select-line` from a mouse bind on a pane in copy mode act at the mouse,
/// as in tmux: begin starts a drag selection there, the others move the
/// cursor there first. Whether it was handled in full.
pub fn copy_command_at_mouse(srv: &mut Server, ctx: &Ctx, pane: PaneId, name: &str) -> bool {
    let Some(t) = ctx.mouse.filter(|t| t.pane == Some(pane)) else {
        return false;
    };
    if !srv.panes.get(&pane).is_some_and(|p| p.copy.is_some()) {
        return false;
    }
    match name {
        "begin-selection" => start_selection(srv, ctx, pane, t),
        // Select the word or line under the mouse: move there, then let the
        // command run as usual.
        "select-word" | "select-line" => {
            move_copy_cursor(srv, pane, t.col, t.row);
            return false;
        }
        "clear-selection" => {
            move_copy_cursor(srv, pane, t.col, t.row);
            if let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut()) {
                cm.apply("clear-selection", None);
            }
        }
        _ => return false,
    }
    true
}

fn start_selection(srv: &mut Server, ctx: &Ctx, pane: PaneId, t: MouseTarget) {
    move_copy_cursor(srv, pane, t.col, t.row);
    if let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut()) {
        cm.apply("begin-selection", None);
    }
    if let Some(id) = ctx.client {
        set_drag(srv, id, Some(Drag::Select { pane }));
    }
}

fn set_drag(srv: &mut Server, id: ClientId, drag: Option<Drag>) {
    if let Some(a) = srv.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
        a.drag = drag;
    }
}

fn set_press(srv: &mut Server, id: ClientId, press: Option<Press>) {
    if let Some(a) = srv.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
        a.press = press;
    }
}

fn move_copy_cursor(srv: &mut Server, pane: PaneId, col: u16, row: u16) {
    let Some(p) = srv.panes.get_mut(&pane) else {
        return;
    };
    let r = p.rect;
    if let Some(cm) = p.copy.as_mut() {
        let y = cm.top + usize::from(row.saturating_sub(r.y).min(r.h.saturating_sub(1)));
        cm.cy = y.min(cm.lines.len().saturating_sub(1));
        cm.cx = usize::from(col.saturating_sub(r.x).min(r.w.saturating_sub(1)));
    }
    let w = p.window;
    srv.mark_window_dirty(w);
}

/// The border cell at (`col`, `row`): which pane it belongs to (the one left
/// of / above it) and its orientation.
fn border_at(rects: &[(PaneId, hjkl_layout::LayoutRect)], col: u16, row: u16) -> Option<Drag> {
    for (p, r) in rects {
        if r.x + r.w == col && row >= r.y && row < r.y + r.h {
            return Some(Drag::Border {
                pane: *p,
                vertical: true,
                at: col,
            });
        }
        if r.y + r.h == row && col >= r.x && col < r.x + r.w {
            return Some(Drag::Border {
                pane: *p,
                vertical: false,
                at: row,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;
    use tmxr_proto::MouseMode;
    use tmxr_term::Pty;

    use super::*;
    use crate::model::Environment;
    use crate::overlay::{
        BoxLook,
        Overlay,
    };
    use crate::popup::Popup;

    fn attached_server() -> (Server, SessionId, PaneId) {
        let (mut srv, _rx) = crate::server::testing::attached(false);
        let sid = srv
            .new_session(
                Some("m".into()),
                std::path::PathBuf::from("/"),
                Environment::default(),
                None,
                None,
                (80, 24),
            )
            .unwrap();
        srv.attach(1, sid);
        let pid = srv.active_pane_of_session(sid).unwrap();
        (srv, sid, pid)
    }

    fn fake_popup(rect: Rect, border: bool) -> Popup {
        let inner = Popup::inner_of(rect, border);
        Popup {
            id: 999,
            spawn: 1,
            pty: Pty::empty(),
            emu: tmxr_term::Emulator::new(inner.height.max(1), inner.width.max(1), 0),
            output: crate::output::OutputHandle::default(),
            rect,
            border,
            title: String::new(),
            look: BoxLook::default(),
            close_on_exit: 0,
            any_key: false,
            exited: false,
            edit: None,
        }
    }

    fn mouse_ev(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn capture_follows_program_mode_with_mouse_off() {
        let (mut srv, _sid, pid) = attached_server();
        // With `mouse on` (default), capture is always full Any.
        assert_eq!(capture(&srv, 1), MouseMode::Any);

        // With `mouse off`, capture tracks the active pane's protocol mode.
        srv.cfg.session.mouse = false;
        assert_eq!(capture(&srv, 1), MouseMode::Off);

        // Protocol mapping covers Press as well as 1000/1002/1003.
        assert_eq!(
            protocol_to_capture(vt1k::MouseProtocolMode::Press),
            MouseMode::Normal
        );

        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?1000h");
        assert_eq!(capture(&srv, 1), MouseMode::Normal);

        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?1002h");
        assert_eq!(capture(&srv, 1), MouseMode::Button);

        srv.panes.get_mut(&pid).unwrap().emu.process(b"\x1b[?1003h");
        assert_eq!(capture(&srv, 1), MouseMode::Any);

        // Copy mode or clock covers the pane, so capture turns off.
        crate::copy::enter(&mut srv, pid, false);
        assert_eq!(capture(&srv, 1), MouseMode::Off);
        crate::copy::leave(&mut srv, pid);
        assert_eq!(capture(&srv, 1), MouseMode::Any);

        srv.panes.get_mut(&pid).unwrap().clock = true;
        assert_eq!(capture(&srv, 1), MouseMode::Off);
        srv.panes.get_mut(&pid).unwrap().clock = false;

        // An open popup's own mouse protocol mode controls capture.
        let popup = fake_popup(Rect::new(10, 5, 20, 10), true);
        assert_eq!(
            popup.emu.screen().mouse_protocol_mode(),
            vt1k::MouseProtocolMode::None
        );
        srv.clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .overlay = Some(Overlay::Popup(Box::new(popup)));
        assert_eq!(capture(&srv, 1), MouseMode::Off);

        if let Some(Overlay::Popup(p)) = srv
            .clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .overlay
            .as_mut()
        {
            p.emu.process(b"\x1b[?1002h\x1b[?1006h");
        }
        assert_eq!(capture(&srv, 1), MouseMode::Button);

        if let Some(Overlay::Popup(p)) = srv
            .clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .overlay
            .as_mut()
        {
            p.exited = true;
        }
        assert_eq!(capture(&srv, 1), MouseMode::Off);

        // With `mouse on`, capture stays Any even with a popup open.
        srv.cfg.session.mouse = true;
        assert_eq!(capture(&srv, 1), MouseMode::Any);
    }

    #[test]
    fn ignored_mouse_motion_does_not_update_key_at() {
        let (mut srv, sid, pid) = attached_server();
        srv.cfg.session.mouse = false;
        // Pane asked for PressRelease (1000) only: motion is ignored.
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?1000h\x1b[?1006h");
        srv.sessions.get_mut(&sid).unwrap().key_at = None;

        handle(&mut srv, 1, mouse_ev(MouseEventKind::Moved, 5, 5));
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "ignored motion with mouse off must not update key_at"
        );

        // An accepted press does update key_at.
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 5, 5),
        );
        assert!(
            srv.sessions[&sid].key_at.is_some(),
            "forwarded press should update key_at"
        );

        // With `mouse on`, an unbound motion over a pane not asking for AnyMotion
        // must also leave key_at untouched.
        srv.cfg.session.mouse = true;
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(&mut srv, 1, mouse_ev(MouseEventKind::Moved, 6, 6));
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "unbound ignored motion with mouse on must not update key_at"
        );
    }

    #[test]
    fn popup_translates_mouse_coordinates_with_mouse_on_and_off() {
        let (mut srv, sid, _pid) = attached_server();
        let mut popup = fake_popup(Rect::new(10, 5, 20, 10), true);
        popup.emu.process(b"\x1b[?1002h\x1b[?1006h");
        // Inner area is (11, 6, 18, 8): client (13, 7) -> local (2, 1) -> SGR (3, 2).
        let down = mouse_ev(MouseEventKind::Down(MouseButton::Left), 13, 7);
        assert_eq!(popup.encode_mouse(&down), b"\x1b[<0;3;2M");
        let drag = mouse_ev(MouseEventKind::Drag(MouseButton::Left), 14, 8);
        assert_eq!(popup.encode_mouse(&drag), b"\x1b[<32;4;3M");
        // Border and outside events are dropped.
        assert!(
            popup
                .encode_mouse(&mouse_ev(MouseEventKind::Down(MouseButton::Left), 10, 5))
                .is_empty()
        );
        assert!(
            popup
                .encode_mouse(&mouse_ev(MouseEventKind::Down(MouseButton::Left), 2, 2))
                .is_empty()
        );
        // Motion is dropped under ButtonMotion (1002).
        assert!(
            popup
                .encode_mouse(&mouse_ev(MouseEventKind::Moved, 13, 7))
                .is_empty()
        );

        srv.clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .overlay = Some(Overlay::Popup(Box::new(popup)));

        for mouse_opt in [true, false] {
            srv.cfg.session.mouse = mouse_opt;
            srv.sessions.get_mut(&sid).unwrap().key_at = None;
            // Outside click does not update key_at.
            handle(
                &mut srv,
                1,
                mouse_ev(MouseEventKind::Down(MouseButton::Left), 2, 2),
            );
            assert!(srv.sessions[&sid].key_at.is_none(), "mouse={mouse_opt}");
            // Inside click is forwarded and updates key_at.
            handle(&mut srv, 1, down);
            assert!(srv.sessions[&sid].key_at.is_some(), "mouse={mouse_opt}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn popup_program_receives_mouse_bytes_with_mouse_on_and_off() {
        let (mut srv, sid, _pid) = attached_server();
        let spec = crate::popup::PopupSpec {
            rect: Rect::new(10, 5, 40, 10),
            border: true,
            title: String::new(),
            look: BoxLook::default(),
            close_on_exit: 0,
            any_key: false,
            session: sid,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "stty raw -echo; printf '\\033[?1002h\\033[?1006hready'; exec cat -v".into(),
            ],
            cwd: std::path::PathBuf::from("/"),
            env: Vec::new(),
            edit: None,
        };
        srv.open_popup(1, spec).unwrap();
        let (popup_id, spawn) = match srv.clients[&1].att.as_ref().unwrap().overlay.as_ref() {
            Some(Overlay::Popup(p)) => (p.id, p.spawn),
            _ => panic!("expected popup"),
        };
        let wait_popup = |srv: &mut Server, needle: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                srv.popup_output(popup_id, spawn);
                let text = match srv.clients[&1].att.as_ref().unwrap().overlay.as_ref() {
                    Some(Overlay::Popup(p)) => p.emu.screen().contents(),
                    _ => String::new(),
                };
                if text.contains(needle) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {needle:?} in popup screen: {text:?}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        wait_popup(&mut srv, "ready");
        // With `mouse on`, click at (13, 7) -> popup-local (2, 1) -> SGR 0;3;2M.
        srv.cfg.session.mouse = true;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 13, 7),
        );
        wait_popup(&mut srv, "^[[<0;3;2M");

        // With `mouse off`, capture reflects popup's ButtonMotion and click reaches it too.
        srv.cfg.session.mouse = false;
        assert_eq!(capture(&srv, 1), MouseMode::Button);
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 14, 8),
        );
        wait_popup(&mut srv, "^[[<0;4;3M");
    }

    #[test]
    fn mouse_off_pass_through_checks_hit_pane_copy_mode() {
        let (mut srv, sid, p1) = attached_server();
        let p2 = srv
            .split(
                p1,
                true,
                false,
                false,
                None,
                std::path::PathBuf::from("/"),
                None,
                &[],
                true,
            )
            .unwrap();
        // Both panes ask for mouse events; p2 is active, p1 is inactive.
        assert_eq!(srv.active_pane_of_session(sid), Some(p2));
        for pid in [p1, p2] {
            srv.panes
                .get_mut(&pid)
                .unwrap()
                .emu
                .process(b"\x1b[?1000h\x1b[?1006h");
        }
        srv.cfg.session.mouse = false;

        let p1_rect = srv.panes[&p1].rect;
        let p2_rect = srv.panes[&p2].rect;
        let click_p1 = mouse_ev(
            MouseEventKind::Down(MouseButton::Left),
            p1_rect.x + 1,
            p1_rect.y + 1,
        );
        let click_p2 = mouse_ev(
            MouseEventKind::Down(MouseButton::Left),
            p2_rect.x + 1,
            p2_rect.y + 1,
        );

        // Copy mode on the INACTIVE pane (p1): clicking p1 must NOT forward,
        // while clicking the active pane (p2) still forwards.
        crate::copy::enter(&mut srv, p1, false);
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(&mut srv, 1, click_p1);
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "click on inactive pane in copy mode must not pass through"
        );
        handle(&mut srv, 1, click_p2);
        assert!(
            srv.sessions[&sid].key_at.is_some(),
            "click on active pane not in copy mode must pass through"
        );

        // Conversely, copy mode on the ACTIVE pane (p2) only blocks clicks on
        // p2; clicking the inactive pane (p1, not in copy mode) passes through.
        crate::copy::leave(&mut srv, p1);
        crate::copy::enter(&mut srv, p2, false);
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(&mut srv, 1, click_p2);
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "click on active pane in copy mode must not pass through"
        );
        handle(&mut srv, 1, click_p1);
        assert!(
            srv.sessions[&sid].key_at.is_some(),
            "click on inactive pane not in copy mode must pass through"
        );
    }

    #[test]
    fn mouse_off_read_only_client_does_not_forward() {
        let (mut srv, sid, pid) = attached_server();
        srv.cfg.session.mouse = false;
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?1000h\x1b[?1006h");

        // Attach-flag read-only client cannot forward clicks to the pane.
        srv.set_attach_read_only(1, true);
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 5, 5),
        );
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "attach_read_only client must not pass mouse events through"
        );

        // User-ACL read-only client cannot forward clicks either.
        srv.set_attach_read_only(1, false);
        srv.set_user_read_only(1, true);
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 5, 5),
        );
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "user_read_only client must not pass mouse events through"
        );

        // Once writable, the same click forwards.
        srv.set_user_read_only(1, false);
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 5, 5),
        );
        assert!(
            srv.sessions[&sid].key_at.is_some(),
            "writable client should pass mouse events through"
        );
    }

    #[test]
    fn mouse_off_with_menu_and_picker_overlays() {
        let (mut srv, sid, pid) = attached_server();
        srv.cfg.session.mouse = false;
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?1000h\x1b[?1006h");

        // Menu overlay: capture is Any even with `mouse off`, and mouse events
        // go to the menu (not passed through to the pane beneath).
        let menu = crate::menu::Menu {
            title: "Test".into(),
            items: vec![
                crate::menu::MenuItem::Command {
                    name: "First".into(),
                    key: None,
                    cmd: "display-message ok".into(),
                    disabled: false,
                },
                crate::menu::MenuItem::Command {
                    name: "Second".into(),
                    key: None,
                    cmd: "display-message two".into(),
                    disabled: false,
                },
            ],
            selected: None,
            look: BoxLook::default(),
            at: Some((10, 5)),
            pane: Some(pid),
            mouse: None,
            mouse_mode: true,
            stay_open: false,
        };
        srv.clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .overlay = Some(Overlay::Menu(Box::new(menu)));
        assert_eq!(capture(&srv, 1), MouseMode::Any);

        // Moving over the first item selects it in the menu without forwarding.
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(&mut srv, 1, mouse_ev(MouseEventKind::Moved, 12, 6));
        match srv.clients[&1].att.as_ref().unwrap().overlay.as_ref() {
            Some(Overlay::Menu(m)) => assert_eq!(m.selected, Some(0)),
            _ => panic!("expected menu overlay"),
        }
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "menu motion must not pass through to the pane"
        );

        // Clicking outside the menu (press + release) closes it without
        // forwarding to the pane.
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 0, 0),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), 0, 0),
        );
        assert!(
            srv.clients[&1].att.as_ref().unwrap().overlay.is_none(),
            "clicking outside the menu should close it"
        );
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "menu click must not pass through to the pane"
        );

        // Non-menu/non-popup overlay (Picker): capture is Off under `mouse off`,
        // and clicks are handled by the picker rather than passing through.
        srv.clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .overlay = Some(Overlay::test_picker(
            vec!["row0".into(), "row1".into()],
            false,
        ));
        assert_eq!(capture(&srv, 1), MouseMode::Off);
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), 5, 5),
        );
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "picker click must not pass through to the pane"
        );
    }

    #[test]
    fn fire_double_clicks_skips_when_mouse_turned_off() {
        let (mut srv, _sid, pid) = attached_server();
        srv.cfg.session.mouse = true;
        let down = mouse_ev(MouseEventKind::Down(MouseButton::Left), 5, 5);

        // Two clicks under `mouse on` queue a pending DoubleClick.
        handle(&mut srv, 1, down);
        handle(&mut srv, 1, down);
        {
            let click = srv
                .clients
                .get_mut(&1)
                .unwrap()
                .att
                .as_mut()
                .unwrap()
                .click
                .as_mut()
                .unwrap();
            assert!(click.double.is_some(), "second click must queue double");
            click.at = Instant::now() - CLICK_TIME - Duration::from_millis(10);
        }

        // Turn `mouse off` before the timer fires: the pending DoubleClick is
        // drained and its bind (which enters copy mode) must NOT run.
        srv.cfg.session.mouse = false;
        fire_double_clicks(&mut srv);
        assert!(
            srv.clients[&1]
                .att
                .as_ref()
                .unwrap()
                .click
                .as_ref()
                .unwrap()
                .double
                .is_none()
        );
        assert!(
            srv.panes[&pid].copy.is_none(),
            "DoubleClick bind must not fire after mouse is turned off"
        );

        // Control: with `mouse on`, the same queued DoubleClick fires the bind.
        srv.cfg.session.mouse = true;
        srv.clients.get_mut(&1).unwrap().att.as_mut().unwrap().click = None;
        handle(&mut srv, 1, down);
        handle(&mut srv, 1, down);
        srv.clients
            .get_mut(&1)
            .unwrap()
            .att
            .as_mut()
            .unwrap()
            .click
            .as_mut()
            .unwrap()
            .at = Instant::now() - CLICK_TIME - Duration::from_millis(10);
        fire_double_clicks(&mut srv);
        assert!(
            srv.panes[&pid].copy.is_some(),
            "DoubleClick bind should fire when mouse stays on"
        );
    }

    #[test]
    fn mouse_capture_updates_second_client_and_after_session_switch() {
        use std::sync::mpsc;
        use tmxr_proto::{
            Hello,
            PROTOCOL_VERSION,
            ServerMsg,
            TerminalInfo,
        };

        let (mut srv, rx1) = crate::server::testing::attached(false);
        let sid_a = srv
            .new_session(
                Some("a".into()),
                std::path::PathBuf::from("/"),
                Environment::default(),
                None,
                None,
                (80, 24),
            )
            .unwrap();
        let sid_b = srv
            .new_session(
                Some("b".into()),
                std::path::PathBuf::from("/"),
                Environment::default(),
                None,
                None,
                (80, 24),
            )
            .unwrap();
        let pane_a = srv.active_pane_of_session(sid_a).unwrap();
        let pane_b = srv.active_pane_of_session(sid_b).unwrap();
        srv.cfg.session.mouse = false;

        // Connect and attach a second client to session A alongside client 1.
        let (tx2, rx2) = mpsc::sync_channel(64);
        let hello2 = Hello {
            protocol: PROTOCOL_VERSION,
            version: String::new(),
            cwd: String::new(),
            pid: 0,
            env: Vec::new(),
            terminal: Some(TerminalInfo {
                cols: 80,
                rows: 24,
                xpixel: 0,
                ypixel: 0,
                term: "xterm-256color".into(),
                job_control: false,
                tty: String::new(),
                colour_answers: false,
            }),
        };
        srv.clients.insert(
            2,
            crate::server::Client {
                id: 2,
                tx: tx2,
                hello: Some(hello2),
                att: None,
                user: String::new(),
                rights: crate::rights::Rights::default(),
                ignore_size: false,
                no_detach_on_destroy: false,
                stdin: crate::server::ClientStdin::default(),
                created: std::time::SystemTime::now(),
                terminal_colours: (None, None),
                theme: None,
                colours_asked: None,
                control: false,
            },
        );
        srv.attach(1, sid_a);
        srv.attach(2, sid_a);

        let drain_mouse = |rx: &mpsc::Receiver<ServerMsg>| -> Vec<MouseMode> {
            let mut modes = Vec::new();
            while let Ok(msg) = rx.try_recv() {
                if let ServerMsg::Mouse(m) = msg {
                    modes.push(m);
                }
            }
            modes
        };
        let redraw_all = |srv: &mut Server| {
            for cid in [1, 2] {
                if let Some(att) = srv.clients.get_mut(&cid).and_then(|c| c.att.as_mut()) {
                    att.dirty = true;
                }
            }
            crate::server::testing::redraw(srv);
        };

        // Baseline render: both clients start at MouseMode::Off.
        redraw_all(&mut srv);
        let _ = drain_mouse(&rx1);
        let _ = drain_mouse(&rx2);

        // Pane A turns on ButtonMotion (?1002h): both clients must receive it.
        srv.panes
            .get_mut(&pane_a)
            .unwrap()
            .emu
            .process(b"\x1b[?1002h");
        redraw_all(&mut srv);
        assert_eq!(drain_mouse(&rx1), vec![MouseMode::Button]);
        assert_eq!(drain_mouse(&rx2), vec![MouseMode::Button]);

        // Pane B wants AnyMotion (?1003h). Switching client 1 to session B
        // sends MouseMode::Any to client 1 without changing client 2.
        srv.panes
            .get_mut(&pane_b)
            .unwrap()
            .emu
            .process(b"\x1b[?1003h");
        srv.switch_client(1, sid_b);
        redraw_all(&mut srv);
        assert_eq!(drain_mouse(&rx1), vec![MouseMode::Any]);
        assert!(
            drain_mouse(&rx2).is_empty(),
            "client 2 stayed on session A and must not receive a redundant Mouse update"
        );
        assert_eq!(capture(&srv, 2), MouseMode::Button);
    }

    #[test]
    fn back_and_forward_buttons_reach_pane_with_mouse_on_and_off() {
        let (mut srv, sid, pid) = attached_server();
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[?1002h\x1b[?1006h");

        for mouse_opt in [true, false] {
            srv.cfg.session.mouse = mouse_opt;
            for button in [MouseButton::Back, MouseButton::Forward] {
                for kind in [
                    MouseEventKind::Down(button),
                    MouseEventKind::Drag(button),
                    MouseEventKind::Up(button),
                ] {
                    srv.sessions.get_mut(&sid).unwrap().key_at = None;
                    handle(&mut srv, 1, mouse_ev(kind, 5, 5));
                    assert!(
                        srv.sessions[&sid].key_at.is_some(),
                        "mouse={mouse_opt} {kind:?} should reach pane"
                    );
                }
            }
        }
    }

    #[test]
    fn mouse_off_drag_into_another_pane_or_from_border_drops_motion() {
        let (mut srv, sid, p1) = attached_server();
        let p2 = srv
            .split(
                p1,
                true,
                false,
                false,
                None,
                std::path::PathBuf::from("/"),
                None,
                &[],
                true,
            )
            .unwrap();
        for pid in [p1, p2] {
            srv.panes
                .get_mut(&pid)
                .unwrap()
                .emu
                .process(b"\x1b[?1002h\x1b[?1006h");
        }
        srv.cfg.session.mouse = false;
        let r1 = srv.panes[&p1].rect;
        let r2 = srv.panes[&p2].rect;

        // Press in p1, drag inside p1 (accepted), drag into p2 (dropped),
        // drag back inside p1 (accepted), release in p2 (accepted).
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), r1.x + 1, r1.y + 1),
        );
        assert!(srv.sessions[&sid].key_at.is_some());

        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r1.x + 2, r1.y + 1),
        );
        assert!(srv.sessions[&sid].key_at.is_some());

        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r2.x + 1, r2.y + 1),
        );
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "drag into another pane with mouse off must drop motion"
        );

        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r1.x + 3, r1.y + 1),
        );
        assert!(srv.sessions[&sid].key_at.is_some());

        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), r2.x + 1, r2.y + 1),
        );
        assert!(srv.sessions[&sid].key_at.is_some());

        // Press on the border between p1 and p2, then drag into p2 (dropped).
        let border_x = r1.x + r1.w;
        srv.sessions.get_mut(&sid).unwrap().key_at = None;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), border_x, r1.y + 1),
        );
        assert!(srv.sessions[&sid].key_at.is_none());
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r2.x + 1, r2.y + 1),
        );
        assert!(
            srv.sessions[&sid].key_at.is_none(),
            "drag from border into pane with mouse off must drop motion"
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), r2.x + 1, r2.y + 1),
        );
    }

    #[test]
    fn mouse_on_drag_past_pane_edge_drops_forwarded_motion_but_keeps_copy_selection() {
        let (mut srv, sid, p1) = attached_server();
        let p2 = srv
            .split(
                p1,
                true,
                false,
                false,
                None,
                std::path::PathBuf::from("/"),
                None,
                &[],
                true,
            )
            .unwrap();
        for pid in [p1, p2] {
            srv.panes
                .get_mut(&pid)
                .unwrap()
                .emu
                .process(b"\x1b[?1002h\x1b[?1006h");
        }
        srv.cfg.session.mouse = true;
        let r2 = srv.panes[&p2].rect;

        // `forward_inner` accepts motions inside p2 and drops motions outside
        // p2 (into p1, onto the border, or onto bottom/top status bars).
        let target_in_p2 = |srv: &Server, ev: MouseEvent| {
            locate(srv, 1, ev, (r2.x + 5, r2.y + 1)).expect("p2 target")
        };
        let inside = mouse_ev(MouseEventKind::Drag(MouseButton::Left), r2.x + 2, r2.y + 1);
        let ctx_in = Ctx {
            client: Some(1),
            pane: Some(p2),
            mouse: Some(target_in_p2(&srv, inside)),
            ..Ctx::default()
        };
        assert_eq!(forward_inner(&mut srv, &ctx_in), Ok(true));

        for (col, row) in [(1, r2.y + 1), (r2.x - 1, r2.y + 1), (r2.x + 5, 23)] {
            let outside = mouse_ev(MouseEventKind::Drag(MouseButton::Left), col, row);
            let ctx_out = Ctx {
                client: Some(1),
                pane: Some(p2),
                mouse: Some(target_in_p2(&srv, outside)),
                ..Ctx::default()
            };
            assert_eq!(
                forward_inner(&mut srv, &ctx_out),
                Ok(false),
                "drag outside pane at ({col}, {row}) must be dropped"
            );
        }

        // With status-position top, dragging onto row 0 (status bar) is also dropped.
        srv.cfg.session.status_position = tmxr_config::StatusPosition::Top;
        let r2 = srv.panes[&p2].rect;
        let on_top_status = mouse_ev(MouseEventKind::Drag(MouseButton::Left), r2.x + 5, 0);
        let ctx_status = Ctx {
            client: Some(1),
            pane: Some(p2),
            mouse: Some(locate(&srv, 1, on_top_status, (r2.x + 5, r2.y + 2)).unwrap()),
            ..Ctx::default()
        };
        assert_eq!(
            forward_inner(&mut srv, &ctx_status),
            Ok(false),
            "drag onto top status bar must be dropped"
        );

        // Unbound drag release clears press and targets the release pane.
        let _ = sid;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), r2.x + 5, r2.y + 2),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), 1, r2.y + 2),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), 1, r2.y + 2),
        );
        assert!(srv.clients[&1].att.as_ref().unwrap().press.is_none());

        // Copy-mode drag selection on a non-mouse pane still clamps past the edge.
        srv.cfg.session.status_position = tmxr_config::StatusPosition::Bottom;
        srv.panes.get_mut(&p2).unwrap().emu.process(b"\x1b[?1002l");
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), r2.x + 5, r2.y + 1),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), 0, r2.y + 1),
        );
        assert!(srv.panes[&p2].copy.is_some());
        assert_eq!(srv.panes[&p2].copy.as_ref().unwrap().cx, 0);
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), 0, r2.y + 1),
        );
    }

    #[cfg(unix)]
    #[test]
    fn mouse_drag_and_buttons_8_9_bytes_match_tmux() {
        use std::sync::{
            Arc,
            Mutex,
        };

        let (mut srv, _sid, p1) = attached_server();
        let p2 = srv
            .split(
                p1,
                true,
                false,
                false,
                None,
                std::path::PathBuf::from("/"),
                None,
                &[],
                true,
            )
            .unwrap();
        let out1 = Arc::new(Mutex::new(Vec::<u8>::new()));
        let out2 = Arc::new(Mutex::new(Vec::<u8>::new()));
        for (pid, buf) in [(p1, &out1), (p2, &out2)] {
            let r = srv.panes[&pid].rect;
            let spec = tmxr_term::SpawnSpec {
                argv: vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "stty raw -echo; printf 'READY\\r\\n'; exec cat -v".into(),
                ],
                cwd: Some(std::path::PathBuf::from("/")),
                rows: r.h,
                cols: r.w,
                ..Default::default()
            };
            let sink_buf = Arc::clone(buf);
            let sink = Arc::new(move |ev| {
                if let tmxr_term::PtyEvent::Output(bytes) = ev {
                    sink_buf.lock().unwrap().extend_from_slice(&bytes);
                }
            });
            let pty = Pty::spawn(&spec, sink).unwrap();
            let pane = srv.panes.get_mut(&pid).unwrap();
            pane.pty = crate::pane_io::PaneIo::Direct(pty);
            pane.emu.process(b"\x1b[?1002h\x1b[?1006h");
        }

        let wait_text = |buf: &Arc<Mutex<Vec<u8>>>, needle: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let s = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
                if s.contains(needle) {
                    return s;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {needle:?} in {s:?}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait_text(&out1, "READY");
        wait_text(&out2, "READY");
        out1.lock().unwrap().clear();
        out2.lock().unwrap().clear();

        let r1 = srv.panes[&p1].rect;
        let r2 = srv.panes[&p2].rect;

        // 1) Buttons 8 and 9 with `mouse on` (unbound) and `mouse off`.
        srv.cfg.session.mouse = true;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Back), r1.x + 2, r1.y + 3),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Back), r1.x + 3, r1.y + 3),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Back), r1.x + 3, r1.y + 3),
        );
        wait_text(&out1, "^[[<128;3;4M^[[<160;4;4M^[[<128;4;4m");
        out1.lock().unwrap().clear();

        srv.cfg.session.mouse = false;
        handle(
            &mut srv,
            1,
            mouse_ev(
                MouseEventKind::Down(MouseButton::Forward),
                r1.x + 2,
                r1.y + 3,
            ),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Forward), r1.x + 2, r1.y + 3),
        );
        wait_text(&out1, "^[[<129;3;4M^[[<129;3;4m");
        out1.lock().unwrap().clear();

        // 2) `mouse off` drag from p1 into p2: motion in p2 is dropped, release goes to p2.
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), r1.x + 4, r1.y + 4),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r1.x + 6, r1.y + 4),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r2.x + 5, r2.y + 4),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), r2.x + 5, r2.y + 4),
        );
        let s1 = wait_text(&out1, "^[[<32;7;5M");
        let s2 = wait_text(&out2, "^[[<0;6;5m");
        assert_eq!(s1.trim(), "^[[<0;5;5M^[[<32;7;5M");
        assert_eq!(s2.trim(), "^[[<0;6;5m");
        out1.lock().unwrap().clear();
        out2.lock().unwrap().clear();

        // 3) `mouse on` drag from p2 past edge into p1: motion in p1 is dropped, release goes to p1.
        srv.cfg.session.mouse = true;
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Down(MouseButton::Left), r2.x + 5, r2.y + 4),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r2.x + 3, r2.y + 4),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Drag(MouseButton::Left), r1.x + 4, r1.y + 4),
        );
        handle(
            &mut srv,
            1,
            mouse_ev(MouseEventKind::Up(MouseButton::Left), r1.x + 4, r1.y + 4),
        );
        let s2 = wait_text(&out2, "^[[<32;4;5M");
        let s1 = wait_text(&out1, "^[[<0;5;5m");
        assert_eq!(s2.trim(), "^[[<0;6;5M^[[<32;4;5M");
        assert_eq!(s1.trim(), "^[[<0;5;5m");
    }
}
