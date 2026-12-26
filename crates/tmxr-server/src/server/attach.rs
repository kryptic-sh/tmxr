//! Attaching clients, and sizing sessions to them.

use crate::cmds::Ctx;
use std::time::Instant;

use ratatui::{
    Terminal,
    TerminalOptions,
    Viewport,
    layout::Rect,
};
use tmxr_proto::ServerMsg;
use tracing::debug;

use super::{
    Attached,
    Server,
};
use crate::backend::{
    AnsiBackend,
    ColourDepth,
};
use crate::model::{
    ClientId,
    SessionId,
    WindowId,
};

/// Derive per-cell pixel dimensions from total terminal pixels and cell count,
/// matching tmux's `tty->xpixel` / `tty->ypixel`.
pub(super) fn cell_pixels(cols: u16, rows: u16, xpixel: u16, ypixel: u16) -> (u16, u16) {
    (xpixel / cols.max(1), ypixel / rows.max(1))
}

impl Server {
    pub fn attach(&mut self, id: ClientId, session: SessionId) {
        let Some(term) = self.client_terminal(id).cloned() else {
            return;
        };
        let (cols, rows) = (term.cols.max(1), term.rows.max(1));
        let (cell_xpixel, cell_ypixel) = cell_pixels(cols, rows, term.xpixel, term.ypixel);
        let area = Rect::new(0, 0, cols, rows);
        let mut backend = AnsiBackend::new(cols, rows);
        backend.set_depth(self.client_depth(id));
        backend.set_glyphs(self.client_glyphs(id));
        backend.set_underline_styles(self.client_underline_styles(id));
        let terminal = Terminal::with_options(
            backend,
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .ok();
        let table = self.default_key_table(session);
        let Some(c) = self.clients.get_mut(&id) else {
            return;
        };
        c.att = Some(Attached {
            session,
            cols,
            rows,
            cell_xpixel,
            cell_ypixel,
            term: terminal,
            table,
            table_at: Instant::now(),
            cursor_style: 0,
            cursor_colour: None,
            repeat_until: None,
            overlay: None,
            message: None,
            message_keep: false,
            message_styled: false,
            last_session: None,
            dirty: true,
            content_dirty: false,
            status_cache: None,
            full_redraw: true,
            resend_cursor_and_title: false,
            locked: false,
            last_input: Instant::now(),
            pending_escape: None,
            pending_escape_release: None,
            drag: None,
            press: None,
            click: None,
            status_ranges: crate::render::StatusRanges::default(),
            mouse: Some(tmxr_proto::MouseMode::Off),
            focus_events: false,
            // Told none until it says its terminal speaks the protocol.
            keyboard_flags: None,
            keyboard_report: tmxr_proto::KeyboardReport::default(),
            keyboard: crate::keyboard::Keyboard::Legacy,
            // Off until it says its terminal has modifyOtherKeys.
            extended_keys: false,
            held: Vec::new(),
            // As tmux's: focused until its terminal reports otherwise.
            focused: true,
            away: false,
            title: None,
            pan: None,
            status_at: Instant::now(),
        });
        self.send(id, ServerMsg::Attached);
        self.make_latest(id);
        self.touch_session(session);
        self.size_session(session);
        let ctx = Ctx {
            client: Some(id),
            pane: self.active_pane_of_session(session),
            ..Ctx::default()
        };
        let scope = crate::hooks::HookScope {
            session: Some(session),
            ..crate::hooks::HookScope::default()
        };
        self.queue_hook("client-created", ctx.clone(), scope);
        self.queue_hook("client-attached", ctx, scope);
        // A config file that could not be used is said where it is seen, as
        // tmux shows its config errors to the first client.
        if let Some(e) = self.config_error.take() {
            self.show_message(id, e);
        }
        self.check_unattached();
    }

    pub fn detach(&mut self, id: ClientId, reason: &str) {
        self.detach_as(id, reason, false, None);
    }

    /// Detach client `id` and have it run the shell command `line` in its
    /// place (`detach-client -E`), with its session's `default-shell`, as
    /// tmux's server_client_exec. An empty line does nothing.
    pub fn detach_and_exec(&mut self, id: ClientId, line: &str) {
        if line.is_empty() {
            return;
        }
        let shell = self.client_session_options(id).default_shell.clone();
        let argv = crate::util::shell_command(line, shell.as_deref());
        self.detach_as(id, "detached", false, Some(argv));
    }

    /// Detach client `id` and have it send its parent process SIGHUP, which
    /// usually closes the terminal it ran in (`detach-client -P`).
    pub fn detach_and_hang_up(&mut self, id: ClientId) {
        self.detach_as(id, "detached and SIGHUP", true, None);
    }

    fn detach_as(&mut self, id: ClientId, reason: &str, hangup: bool, exec: Option<Vec<String>>) {
        self.release_held(id);
        let Some(c) = self.clients.get_mut(&id) else {
            return;
        };
        let Some(att) = c.att.take() else {
            return;
        };
        let name = self
            .sessions
            .get(&att.session)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let reason = if reason.starts_with("detached") {
            format!("{reason} (from session {name})")
        } else {
            reason.to_owned()
        };
        // Leave the alternate screen state as the client found it; the client
        // restores its own terminal modes on receiving this.
        self.send_last(
            id,
            ServerMsg::Detached {
                reason,
                hangup,
                exec,
            },
        );
        self.clients.remove(&id);
        self.leave_session(att.session);
        let ctx = Ctx {
            pane: self.active_pane_of_session(att.session),
            ..Ctx::default()
        };
        let scope = crate::hooks::HookScope {
            session: Some(att.session),
            ..crate::hooks::HookScope::default()
        };
        self.queue_hook("client-detached", ctx.clone(), scope);
        self.queue_hook("client-closed", ctx, scope);
        self.client_gone(id);
    }

    /// What an attached client leaving changes, however it went, as tmux's
    /// server_client_lost: its palette requests go, its windows find
    /// another latest client, and every window is sized again without it.
    pub(crate) fn client_gone(&mut self, id: ClientId) {
        self.cancel_colour_requests(id);
        self.latest_gone(id);
        self.size_all_sessions();
        self.check_unattached();
    }

    /// A client stops showing `session`: what it shows from now on is news.
    pub(crate) fn leave_session(&mut self, session: SessionId) {
        if let Some(s) = self.sessions.get_mut(&session) {
            s.seen = Instant::now();
        }
    }

    /// Whether `session` printed since a client last showed it, and none
    /// shows it now: its row in the session picker is marked.
    pub fn session_has_news(&self, session: SessionId) -> bool {
        let Some(s) = self.sessions.get(&session) else {
            return false;
        };
        let shown = self
            .clients
            .values()
            .any(|c| c.att.as_ref().is_some_and(|a| a.shows(session)));
        !shown
            && s.windows
                .values()
                .filter_map(|w| self.windows.get(w))
                .any(|w| w.last_output > s.seen)
    }

    /// Point an attached client at another session.
    pub fn switch_client(&mut self, id: ClientId, session: SessionId) {
        let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
            return;
        };
        let left = (att.session != session).then_some(att.session);
        if let Some(left) = left {
            att.last_session = Some(left);
            att.session = session;
            // A new session starts the status timer again, as tmux's.
            att.status_at = Instant::now();
        }
        att.dirty = true;
        att.full_redraw = true;
        if let Some(left) = left {
            self.leave_session(left);
        }
        self.make_latest(id);
        self.touch_session(session);
        // The session it left loses a client too.
        self.size_all_sessions();
        self.check_unattached();
    }

    /// The environment client `id`'s hello carried.
    fn client_env(&self, id: ClientId) -> &[(String, String)] {
        self.clients
            .get(&id)
            .and_then(|c| c.hello.as_ref())
            .map(|h| h.env.as_slice())
            .unwrap_or_default()
    }

    /// The colours client `id` gets (`rgb-colour`), `auto` decided from
    /// the environment its hello carried ([`ColourDepth::resolve`]).
    pub fn client_depth(&self, id: ClientId) -> ColourDepth {
        let env = self.client_env(id);
        ColourDepth::resolve(&self.cfg.rgb_colour, |k| {
            env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
        })
    }

    /// The glyphs client `id` gets (`glyphs`), `auto` decided from the
    /// environment its hello carried.
    pub fn client_glyphs(&self, id: ClientId) -> capr::Glyphs {
        // Checked when set and when the config is read, so `auto` is only
        // a fallback.
        let mode = crate::backend::glyph_mode(&self.cfg.glyphs).unwrap_or_default();
        let env = self.client_env(id);
        capr::GlyphMode::resolve_with(mode, |k| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| std::ffi::OsString::from(v))
        })
    }

    /// Whether client `id`'s terminal draws underline styles and colours
    /// (SGR 4:1 to 4:5 and 58), tmux's `usstyle`: decided from its `TERM`,
    /// a terminal whose terminfo entry has tmux's `Smulx` (ncurses 6.5:
    /// alacritty, foot, wezterm, vte, tmux) or that draws them without one
    /// shipped (kitty, ghostty). Unlike tmux, the colour goes with the
    /// styles: those entries lack `Setulc`, though the terminals draw it.
    pub fn client_underline_styles(&self, id: ClientId) -> bool {
        const TERMS: &[&str] = &[
            "alacritty",
            "foot",
            "wezterm",
            "vte",
            "tmux",
            "xterm-kitty",
            "xterm-ghostty",
        ];
        let term = self
            .clients
            .get(&id)
            .and_then(|c| c.hello.as_ref())
            .and_then(|h| h.env.iter().find(|(n, _)| n == "TERM"))
            .map_or("", |(_, v)| v.as_str());
        TERMS
            .iter()
            .any(|t| term == *t || term.starts_with(&format!("{t}-")))
    }

    /// Re-read `rgb-colour` and `glyphs` for every attached client.
    pub fn apply_client_terminals(&mut self) {
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            let (depth, glyphs) = (self.client_depth(id), self.client_glyphs(id));
            if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
                if let Some(t) = a.term.as_mut() {
                    t.backend_mut().set_depth(depth);
                    t.backend_mut().set_glyphs(glyphs);
                }
                a.full_redraw = true;
                a.dirty = true;
                // The title is converted too, and only sent when it changes.
                a.resend_cursor_and_title = true;
            }
        }
    }

    /// Hand each client's terminal to its session's `lock-command` until it
    /// exits; a client already locked is left as it is, and one whose
    /// `lock-command` is empty is not locked.
    pub fn lock_clients(&mut self, clients: &[ClientId]) -> Result<(), String> {
        let mut unlockable = false;
        for &c in clients {
            let command = self.client_session_options(c).lock_command.clone();
            let Some(att) = self.clients.get_mut(&c).and_then(|c| c.att.as_mut()) else {
                continue;
            };
            if command.is_empty() {
                unlockable = true;
            } else if !att.locked {
                att.locked = true;
                self.send(c, ServerMsg::Lock { command });
            }
        }
        if unlockable {
            return Err("lock-command is empty".into());
        }
        Ok(())
    }

    /// `lock-after-time`: lock each client idle as long as its session's
    /// says (none when that is 0 or its `lock-command` is empty).
    /// Mark the clients with no input for `client-away-time` away, and size
    /// the windows again when one goes.
    pub fn mark_away_clients(&mut self) {
        let secs = self.cfg.client_away_time;
        if secs == 0 {
            return;
        }
        let limit = std::time::Duration::from_secs(secs);
        let mut changed = false;
        for a in self.clients.values_mut().filter_map(|c| c.att.as_mut()) {
            if !a.away && a.last_input.elapsed() >= limit {
                a.away = true;
                changed = true;
            }
        }
        if changed {
            self.size_all_sessions();
        }
    }

    /// Size every session's windows again: a client's own change (away,
    /// back, focus) can reach a window linked into another session.
    pub fn size_all_sessions(&mut self) {
        let sessions: Vec<SessionId> = self.sessions.keys().copied().collect();
        for s in sessions {
            self.size_session(s);
        }
    }

    pub fn lock_idle_clients(&mut self) {
        let idle: Vec<ClientId> = self
            .clients
            .values()
            .filter(|c| {
                let opts = self.client_session_options(c.id);
                let secs = opts.lock_after_time;
                secs != 0
                    && !opts.lock_command.is_empty()
                    && c.att.as_ref().is_some_and(|a| {
                        !a.locked && a.last_input.elapsed() >= std::time::Duration::from_secs(secs)
                    })
            })
            .map(|c| c.id)
            .collect();
        if !idle.is_empty()
            && let Err(e) = self.lock_clients(&idle)
        {
            self.log_message(format!("lock-after-time: {e}"));
        }
    }

    pub fn touch_session(&mut self, session: SessionId) {
        if let Some(s) = self.sessions.get_mut(&session) {
            s.last_used = Instant::now();
            s.key_at = Some(s.last_used);
            s.activity = std::time::SystemTime::now();
            s.last_attached = Some(s.activity);
        }
    }

    /// Size every window of `session` for the attached client that used it
    /// most recently (tmux's `window-size latest`). A client attached with
    /// `-f ignore-size` counts only while every attached client has it, as
    /// tmux's `ignore_client_size`.
    pub fn size_session(&mut self, session: SessionId) {
        let windows: Vec<WindowId> = self
            .sessions
            .get(&session)
            .map(|s| s.windows.values().copied().collect())
            .unwrap_or_default();
        for w in windows {
            let Some((cols, rows, xpixel, ypixel)) = self.window_client_size(w) else {
                continue;
            };
            if let Some(win) = self.windows.get_mut(&w)
                && (win.cols, win.rows, win.xpixel, win.ypixel) != (cols, rows, xpixel, ypixel)
            {
                win.cols = cols;
                win.rows = rows;
                win.xpixel = xpixel;
                win.ypixel = ypixel;
                self.relayout(w);
            }
        }
    }

    /// The size window `w` takes from its clients, as tmux's
    /// recalculate_size and clients_calculate_size: every attached client
    /// whose session holds it (with `aggressive-resize`, only those whose
    /// session shows it), less its status line; by `window-size`, the
    /// largest or smallest each way, or the window's latest client when
    /// more than one has it. `None` keeps the size: `manual`, or no client.
    fn window_client_size(&self, w: WindowId) -> Option<(u16, u16, u16, u16)> {
        let options = self.window_options(w);
        let attached = || {
            self.clients
                .values()
                .filter_map(|c| Some((c, c.att.as_ref()?)))
        };
        let all_ignore = attached().all(|(c, _)| c.ignore_size);
        let holds = |session: SessionId| {
            self.sessions
                .get(&session)
                .is_some_and(|s| s.windows.values().any(|&x| x == w))
        };
        let shows = |session: SessionId| {
            self.sessions
                .get(&session)
                .and_then(crate::model::Session::current_window)
                == Some(w)
        };
        // As tmux's clients_with_window: the clients that size windows.
        // A client away or out of focus gives no size while one in use does
        // (tmxr's: tmux counts every client).
        let in_use = |c: &crate::server::Client, a: &crate::server::Attached| {
            (all_ignore || !c.ignore_size) && a.focused && !a.away
        };
        let none_in_use = !attached().any(|(c, a)| in_use(c, a));
        let gives_size = |c: &crate::server::Client, a: &crate::server::Attached| {
            (all_ignore || !c.ignore_size) && (none_in_use || in_use(c, a))
        };
        let with_window = attached()
            .filter(|(c, a)| gives_size(c, a) && holds(a.session))
            .count();
        let latest = self.windows.get(&w).and_then(|win| win.latest);
        let sizes: Vec<(u16, u16, u16, u16)> = attached()
            .filter(|(c, a)| gives_size(c, a))
            .filter(|(_, a)| {
                if options.aggressive_resize {
                    shows(a.session)
                } else {
                    holds(a.session)
                }
            })
            .filter(|(c, _)| {
                options.window_size != tmxr_config::WindowSize::Latest
                    || with_window <= 1
                    || latest == Some(c.id)
            })
            .map(|(_, a)| {
                (
                    a.cols,
                    a.rows.saturating_sub(self.status_rows(a.session)).max(1),
                    a.cell_xpixel,
                    a.cell_ypixel,
                )
            })
            .collect();
        if sizes.is_empty() {
            return None;
        }
        match options.window_size {
            tmxr_config::WindowSize::Largest => Some(
                sizes
                    .iter()
                    .fold((0, 0, 0, 0), |(c, r, xp, yp), &(x, y, cxp, cyp)| {
                        (c.max(x), r.max(y), xp.max(cxp), yp.max(cyp))
                    }),
            ),
            tmxr_config::WindowSize::Smallest | tmxr_config::WindowSize::Latest => {
                let (cols, rows) = sizes
                    .iter()
                    .fold((u16::MAX, u16::MAX), |(c, r), &(x, y, _, _)| {
                        (c.min(x), r.min(y))
                    });
                let xpixel = sizes
                    .iter()
                    .filter(|&&(_, _, xp, _)| xp > 0)
                    .map(|&(_, _, xp, _)| xp)
                    .min()
                    .unwrap_or(0);
                let ypixel = sizes
                    .iter()
                    .filter(|&&(_, _, _, yp)| yp > 0)
                    .map(|&(_, _, _, yp)| yp)
                    .min()
                    .unwrap_or(0);
                Some((cols, rows, xpixel, ypixel))
            }
            tmxr_config::WindowSize::Manual => None,
        }
    }

    /// Recompute pane rects for a window and resize panes whose size changed.
    pub fn relayout(&mut self, window: WindowId) {
        let (cell_xpixel, cell_ypixel) = self
            .windows
            .get(&window)
            .map_or((0, 0), |w| (w.xpixel, w.ypixel));
        // Each pane gets its cell less its reserved scrollbar (`on`), if any.
        let rects: Vec<_> = self
            .pane_cells(window)
            .into_iter()
            .map(|(pid, cell)| {
                (
                    pid,
                    crate::scrollbar::content(cell, crate::scrollbar::reserve(self, pid)),
                )
            })
            .collect();
        for (pid, r) in rects {
            if let Some(p) = self.panes.get_mut(&pid) {
                let cells_changed = (p.rect.w, p.rect.h) != (r.w, r.h);
                let pixels_changed = p.emu.cell_pixel_size() != (cell_xpixel, cell_ypixel);
                p.rect = r;
                if pixels_changed {
                    p.emu.set_cell_pixel_size(cell_xpixel, cell_ypixel);
                }
                if (cells_changed || pixels_changed) && r.w > 0 && r.h > 0 {
                    if cells_changed {
                        p.emu.resize(r.h, r.w);
                        if let Some(view) = p.view.as_mut() {
                            view.resize(r.h, r.w);
                        }
                        if let Some(cm) = p.copy.as_mut() {
                            cm.resize(r.w, r.h);
                        }
                        if let Some(cm) = p.saved_copy.as_mut() {
                            cm.resize(r.w, r.h);
                        }
                    }
                    let pw = r.w.saturating_mul(cell_xpixel);
                    let ph = r.h.saturating_mul(cell_ypixel);
                    if let Err(e) = p.pty.resize(r.h, r.w, pw, ph) {
                        debug!(pane = pid, error = %e, "pty resize failed");
                    }
                }
            }
        }
        self.mark_window_dirty(window);
    }

    /// Lay out `pane`'s window again if `pane-scrollbars` is `on`: whether it
    /// reserves columns can change with the alternate screen, as tmux 3.8's
    /// `layout_fix_panes` calls do.
    pub fn refit_scrollbar(&mut self, pane: crate::model::PaneId) {
        if let Some(w) = self.panes.get(&pane).map(|p| p.window)
            && self.pane_options(pane).pane_scrollbars == tmxr_config::Scrollbars::On
        {
            self.relayout(w);
        }
    }

    /// Reveal `pane`'s overlay scrollbar (`modal` or `auto-hide`) for
    /// `pane-scrollbars-timeout` ms, as tmux 3.8's
    /// `window_pane_scrollbar_show`.
    pub fn show_scrollbar(&mut self, pane: crate::model::PaneId) {
        if crate::scrollbar::overlay_bar(self, pane).is_none() {
            return;
        }
        let timeout = self.pane_options(pane).pane_scrollbars_timeout;
        if timeout == 0 {
            return;
        }
        let now = std::time::Instant::now();
        let until = now + std::time::Duration::from_millis(timeout);
        if let Some(p) = self.panes.get_mut(&pane) {
            let was_shown = p.scrollbar_shown_until.is_some_and(|t| t > now);
            p.scrollbar_shown_until = Some(until);
            let window = p.window;
            if !was_shown {
                self.mark_window_dirty(window);
            }
        }
    }
}
