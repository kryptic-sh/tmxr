//! Input from attached clients: keys, mouse, paste, binds.

use std::time::{
    Duration,
    Instant,
};

use ratatui::layout::Rect;
use tmxr_command::Key;
use tmxr_term::encode::is_modifier_key;
use tmxr_term::{
    conpty_key,
    encode_key,
    encode_paste,
};
use ttyr::event::{
    ColorScheme,
    Event as TermEvent,
    KeyCode,
    KeyEvent,
    KeyEventKind,
    KeyModifiers,
    Report,
};

use super::Server;
use crate::cmds::{
    Ctx,
    Outcome,
};
use crate::model::{
    ClientId,
    PaneId,
    SessionId,
};
use crate::overlay::{
    Overlay,
    OverlayAction,
};

/// The most names a prompt's completion menu shows, as tmux 3.6's (its
/// items' keys are the digits).
const MENU_ITEMS: usize = 10;

impl Server {
    /// Events client `id`'s terminal sent together, as tmux's
    /// server_client_handle_key takes one read: a menu, popup or
    /// `display-panes` open as they arrive takes its events at once, and
    /// the others run in order, one's commands before the next, but an
    /// overlay of those kinds one of them opens does not see the rest. So
    /// a right click's release, read with its press, does not close the
    /// menu the press opened.
    pub(super) fn inputs(&mut self, id: ClientId, events: Vec<TermEvent>) {
        let mut waiting = Vec::new();
        for ev in events {
            if self.tmux_overlay(id).is_some() {
                self.input(id, ev);
            } else {
                waiting.push(ev);
            }
        }
        for ev in waiting {
            let opened = self.tmux_overlay(id).and_then(|a| a.overlay.take());
            self.input(id, ev);
            // An overlay the event opened in turn takes its place.
            if let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut())
                && att.overlay.is_none()
            {
                att.overlay = opened;
            }
        }
    }

    /// Client `id`'s attachment, if what it shows over its window is one of
    /// the overlays tmux has (a menu, popup or `display-panes`). tmxr's
    /// pickers and prompts still take keys read with the key that opened
    /// them: tmux's modes do too, but its prompt does not, which tmxr keeps
    /// so a command typed in one go reaches its prompt.
    fn tmux_overlay(&mut self, id: ClientId) -> Option<&mut super::Attached> {
        self.clients
            .get_mut(&id)
            .and_then(|c| c.att.as_mut())
            .filter(|a| {
                matches!(
                    a.overlay,
                    Some(Overlay::Menu(_) | Overlay::Popup(_) | Overlay::Panes { .. })
                )
            })
    }

    fn input(&mut self, id: ClientId, ev: TermEvent) {
        match ev {
            // The terminal answering a query is not the client's activity.
            TermEvent::Report(Report::TerminalColor(colour)) => {
                self.terminal_colour(id, colour);
                return;
            }
            // A mouse button tmxr has no number for.
            TermEvent::Mouse(m) if !crate::mouse::numbered(&m) => return,
            TermEvent::Key(_)
            | TermEvent::Mouse(_)
            | TermEvent::Paste(_)
            | TermEvent::Resize(..)
            | TermEvent::FocusGained
            | TermEvent::FocusLost
            | TermEvent::Report(Report::ColorScheme(_)) => {}
            // An allow-list, so an event ttyr adds later is no activity and
            // flushes no held Escape until tmxr reads it.
            _ => return,
        }
        let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
            return;
        };
        att.last_input = Instant::now();
        // Back from away, or focus changing, sizes the windows again.
        let came_back = std::mem::take(&mut att.away);
        let focused = att.focused;
        let session = att.session;
        // Everything but a key's release, a modifier key and losing focus
        // makes the client its window's latest, as tmux's
        // server_client_key_callback and its resize do (tmux sees neither
        // of those keys).
        let latest = match &ev {
            TermEvent::FocusLost => false,
            TermEvent::Key(k) => !not_typed(k),
            _ => true,
        };
        if let TermEvent::Key(k) = &ev {
            self.pressed_again(id, k);
        }
        let Some(ev) = self.escape_time(id, ev) else {
            return;
        };
        match ev {
            TermEvent::Key(k) if k.kind == KeyEventKind::Release => self.client_release(id, &k),
            TermEvent::Key(k) if is_modifier_key(k.key) => self.client_modifier_key(id, &k),
            TermEvent::Key(k) => self.client_key(id, k, false),
            // The terminal's color scheme, as tmux's
            // server_client_report_theme: kept, and its hook run on every
            // report.
            TermEvent::Report(Report::ColorScheme(scheme)) => {
                let hook = match scheme {
                    ColorScheme::Dark => "client-dark-theme",
                    ColorScheme::Light => "client-light-theme",
                    // A scheme tmux has no name for.
                    _ => return,
                };
                if let Some(c) = self.clients.get_mut(&id) {
                    c.theme = Some(scheme);
                }
                // Its colours have likely changed with it.
                self.ask_terminal_colours(id, true);
                let ctx = crate::cmds::Ctx {
                    client: Some(id),
                    ..crate::cmds::Ctx::default()
                };
                self.queue_hook(hook, ctx, crate::hooks::HookScope::default());
            }
            TermEvent::Paste(text) => {
                let read_only = self.client_read_only(id);
                if let Some(ov) = self
                    .clients
                    .get_mut(&id)
                    .and_then(|c| c.att.as_mut())
                    .and_then(|a| a.overlay.as_mut())
                {
                    // A popup's paste goes to its program.
                    if !(read_only && matches!(ov, Overlay::Popup(_))) {
                        ov.paste(&text);
                        self.mark_client_dirty(id);
                    }
                } else if !read_only {
                    self.paste_to_active(session, &text);
                }
            }
            TermEvent::Resize(cols, rows) => {
                self.resize_client(id, cols, rows, None);
            }
            TermEvent::Mouse(m) => crate::mouse::handle(self, id, m),
            TermEvent::FocusGained | TermEvent::FocusLost => {
                let gained = matches!(ev, TermEvent::FocusGained);
                if let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
                    att.focused = gained;
                }
                let ctx = crate::cmds::Ctx {
                    client: Some(id),
                    ..crate::cmds::Ctx::default()
                };
                let hook = if gained {
                    "client-focus-in"
                } else {
                    "client-focus-out"
                };
                self.queue_hook(hook, ctx, crate::hooks::HookScope::default());
            }
            // Turned away at the top.
            _ => {}
        }
        if latest {
            self.update_latest(id);
        }
        let refocused = self
            .clients
            .get(&id)
            .and_then(|c| c.att.as_ref())
            .is_some_and(|a| a.focused != focused);
        if came_back || refocused {
            self.size_all_sessions();
        }
    }

    /// Resize attached client `id` to `cols` x `rows` and, when `pixels` is
    /// given (`ClientMsg::Resize`), update its per-cell pixel dimensions.
    pub(crate) fn resize_client(
        &mut self,
        id: ClientId,
        cols: u16,
        rows: u16,
        pixels: Option<(u16, u16)>,
    ) {
        let Some((session, peeked)) =
            self.clients
                .get_mut(&id)
                .and_then(|c| c.att.as_mut())
                .map(|att| {
                    (att.cols, att.rows) = super::terminal_size(cols, rows);
                    if let Some((xpixel, ypixel)) = pixels {
                        (att.cell_xpixel, att.cell_ypixel) =
                            super::attach::cell_pixels(att.cols, att.rows, xpixel, ypixel);
                    }
                    att.full_redraw = true;
                    att.dirty = true;
                    if let Some(t) = att.term.as_mut() {
                        t.backend_mut().set_size(att.cols, att.rows);
                        let _ = t.resize(Rect::new(0, 0, att.cols, att.rows));
                    }
                    if let Some(crate::overlay::Overlay::Popup(p)) = att.overlay.as_mut() {
                        p.fit(att.cols, att.rows, (att.cell_xpixel, att.cell_ypixel));
                    }
                    (att.session, att.overlay.as_ref().and_then(Overlay::peeked))
                })
        else {
            return;
        };
        self.size_session(session);
        if let Some(p) = peeked
            && p != session
        {
            self.size_session(p);
        }
        self.ask_terminal_colours(id, false);
    }

    /// Make client `id` its current window's latest client, running
    /// `client-active` when that changes it, as tmux's
    /// server_client_update_latest.
    pub(crate) fn update_latest(&mut self, id: ClientId) {
        if self.make_latest(id) {
            // Under `window-size latest` the window takes this client's
            // size, as tmux's server_client_update_latest.
            self.size_all_sessions();
            let ctx = crate::cmds::Ctx {
                client: Some(id),
                ..crate::cmds::Ctx::default()
            };
            self.queue_hook("client-active", ctx, crate::hooks::HookScope::default());
        }
    }

    /// Make client `id` its current window's latest client with no hook,
    /// as attaching and switching do in tmux; whether that changed it.
    pub(crate) fn make_latest(&mut self, id: ClientId) -> bool {
        let Some(session) = self
            .clients
            .get(&id)
            .and_then(|c| c.att.as_ref())
            .map(|a| a.session)
        else {
            return false;
        };
        let Some(w) = self
            .sessions
            .get(&session)
            .and_then(crate::model::Session::current_window)
            .and_then(|w| self.windows.get_mut(&w))
        else {
            return false;
        };
        w.latest.replace(id) != Some(id)
    }

    /// Client `id` has gone: each window it was the latest client of goes
    /// to the most recently active other client showing it, as tmux's
    /// server_client_lost does.
    pub(crate) fn latest_gone(&mut self, id: ClientId) {
        let windows: Vec<_> = self
            .windows
            .values_mut()
            .filter(|w| w.latest == Some(id))
            .map(|w| {
                w.latest = None;
                w.id
            })
            .collect();
        for wid in windows {
            let next = self
                .clients
                .values()
                .filter(|c| c.id != id)
                .filter_map(|c| c.att.as_ref().map(|a| (c.id, a.session, a.last_input)))
                .filter(|(_, s, _)| {
                    self.sessions
                        .get(s)
                        .and_then(crate::model::Session::current_window)
                        == Some(wid)
                })
                .max_by_key(|(_, _, t)| *t)
                .map(|(c, _, _)| c);
            if let Some(c) = next {
                self.update_latest(c);
            }
        }
    }

    /// Add a submitted prompt entry to its type's history: the same entry
    /// twice in a row is kept once, and the oldest go past the limit.
    /// The names client `id`'s prompt's Tab completes from: commands and
    /// their aliases, option names and layouts, the sessions and their
    /// windows; and how many items its menu has room for.
    fn prompt_completions(&self, id: ClientId) -> crate::overlay::Completions {
        let commands = tmxr_command::table::COMMANDS
            .iter()
            .flat_map(|c| std::iter::once(c.name).chain(c.alias))
            .map(str::to_owned)
            .collect();
        let others = crate::cmds::SERVER_OPTIONS
            .iter()
            .chain(tmxr_config::SessionOptions::NAMES)
            .chain(tmxr_config::WindowOptions::NAMES)
            .chain(tmxr_config::PANE_OPTIONS)
            .chain(crate::layout::PRESETS)
            .map(|n| (*n).to_owned())
            .collect();
        let sessions = self
            .sessions
            .values()
            .map(|s| (s.name.clone(), s.id))
            .collect();
        let windows = self
            .sessions
            .values()
            .flat_map(|s| {
                s.windows.iter().filter_map(|(i, w)| {
                    let name = self.windows.get(w)?.name.clone();
                    Some((s.name.clone(), *i, name))
                })
            })
            .collect();
        let att = self.clients.get(&id).and_then(|c| c.att.as_ref());
        let current = att
            .and_then(|a| self.sessions.get(&a.session))
            .map(|s| s.name.clone());
        // tmux's: the rows off the status line, less the menu's border.
        let free = att.map_or(0, |a| {
            usize::from(a.rows.saturating_sub(self.client_status_rows(id)))
        });
        crate::overlay::Completions {
            commands,
            others,
            sessions,
            windows,
            current,
            menu_rows: free.saturating_sub(2).min(MENU_ITEMS),
        }
    }

    pub fn remember_prompt(&mut self, kind: &str, entry: String) {
        if entry.is_empty() {
            return;
        }
        let limit = self.cfg.prompt_history_limit;
        let list = self.prompt_history.entry(kind.to_owned()).or_default();
        if list.last() != Some(&entry) {
            list.push(entry);
        }
        let excess = list.len().saturating_sub(limit);
        list.drain(..excess);
    }

    /// The key table for `pane` in copy mode.
    pub fn copy_table(&self, pane: PaneId) -> &'static str {
        if self.emacs_keys(pane) {
            "copy-mode"
        } else {
            "copy-mode-vi"
        }
    }

    /// `mode-keys emacs` for `pane`.
    fn emacs_keys(&self, pane: PaneId) -> bool {
        self.pane_options(pane).mode_keys == tmxr_config::ModeKeys::Emacs
    }

    pub fn active_pane_of_session(&self, session: SessionId) -> Option<PaneId> {
        let w = self.sessions.get(&session)?.current_window()?;
        self.windows.get(&w).map(|w| w.active)
    }

    /// A mouse event on client `id`'s open menu: tmux's rules in
    /// [`crate::menu::Menu::mouse`], an item it chooses run against the
    /// menu's target.
    pub fn menu_mouse(&mut self, id: ClientId, m: ttyr::event::MouseEvent) {
        let base = self.ctx_of(id);
        let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
            return;
        };
        // The whole client, as the menu is drawn in.
        let (cols, rows) = (att.cols, att.rows);
        let Some(Overlay::Menu(mut menu)) = att.overlay.take() else {
            return;
        };
        let action = menu.mouse(&m, cols, rows);
        att.dirty = true;
        let ctx = Ctx {
            pane: menu.pane,
            mouse: menu.mouse,
            ..base
        };
        match action {
            OverlayAction::Run(cmd) => self.run_bind_ctx(id, &ctx, &cmd),
            OverlayAction::Close => {}
            _ => att.overlay = Some(Overlay::Menu(menu)),
        }
    }

    /// What client `id`'s overlay `ov`, taken out to be given an event,
    /// answered with `action` (not `Pass`): put back, closed, or the
    /// command, switch or edit it chose carried out. `peeked` is the
    /// session the overlay showed before the event, seen once it moves on.
    fn overlay_done(
        &mut self,
        id: ClientId,
        ov: Overlay,
        action: OverlayAction,
        peeked: Option<SessionId>,
    ) {
        // A menu's item runs against the menu's target, as tmux's.
        let menu_ctx = match &ov {
            Overlay::Menu(m) => Some(Ctx {
                pane: m.pane,
                mouse: m.mouse,
                ..self.ctx_of(id)
            }),
            _ => None,
        };
        let read_only = self.client_read_only(id);
        // The history is the server's, shown to every client.
        if let Overlay::Prompt(p) = &ov
            && p.submitted
            && !p.key
            && !read_only
        {
            self.remember_prompt(&p.kind, p.text());
        }
        match action {
            OverlayAction::Keep => {
                if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
                    a.overlay = Some(ov);
                }
            }
            OverlayAction::Close => {}
            // Answered before this match.
            OverlayAction::Pass => {}
            OverlayAction::Run(cmd) => {
                let mut ctx = menu_ctx.unwrap_or_else(|| self.bind_ctx(id, None));
                if matches!(&ov, Overlay::Picker(p) if p.read_only) {
                    ctx.authority = crate::rights::Authority::ReadOnly;
                }
                self.run_bind_ctx(id, &ctx, &cmd);
            }
            OverlayAction::Preview(cmd) => {
                self.run_bind(id, &cmd, None);
                // The prompt stays, unless the command opened something
                // in its place.
                if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut())
                    && a.overlay.is_none()
                {
                    a.overlay = Some(ov);
                }
            }
            OverlayAction::Edit(line) => {
                if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
                    a.overlay = Some(Overlay::prompt(":".into(), line, None));
                }
            }
            // An editor is a program started, and a session's current window
            // is everyone's on it.
            OverlayAction::EditBuffer(..) if read_only => {
                self.show_caused(id, true, "the client is read-only".into());
            }
            OverlayAction::SwitchWindow(sid, idx) if read_only => {
                if self.sessions.get(&sid).is_some_and(|s| s.current == idx) {
                    self.switch_client(id, sid);
                } else {
                    self.show_caused(id, true, "the client is read-only".into());
                }
            }
            OverlayAction::EditBuffer(name, reopen) => {
                if let Err(e) = self.edit_buffer(id, &name, reopen) {
                    self.show_message_for(id, e, None, false, false);
                }
            }
            OverlayAction::Switch(sid) => self.switch_client(id, sid),
            OverlayAction::SwitchWindow(sid, idx) => {
                self.switch_client(id, sid);
                let _ = self.select_window(sid, idx);
            }
        }
        // A session the picker showed has been seen once it moves
        // on or closes.
        let now = self
            .clients
            .get(&id)
            .and_then(|c| c.att.as_ref())
            .and_then(|a| a.overlay.as_ref())
            .and_then(Overlay::peeked);
        if now != peeked {
            if let Some(left) = peeked {
                self.leave_session(left);
                self.size_session(left);
            }
            if let Some(s) = now {
                self.size_session(s);
            }
        }
        self.mark_client_dirty(id);
    }

    /// A mouse event on client `id`'s open picker: a click on a row picks
    /// it, as Enter there does, and one on the close button closes the
    /// picker. The click is taken on its release, so the release does not
    /// reach whatever is under a picker the press closed.
    pub fn picker_mouse(&mut self, id: ClientId, m: ttyr::event::MouseEvent) {
        use crate::render::PickerHit;
        use ttyr::event::{
            MouseButton,
            MouseEventKind,
        };
        if m.kind != MouseEventKind::Up(MouseButton::Left) {
            return;
        }
        let Some(hit) = crate::render::picker_hit(self, id, m.column, m.row) else {
            return;
        };
        let Some(mut ov) = self
            .clients
            .get_mut(&id)
            .and_then(|c| c.att.as_mut())
            .and_then(|a| a.overlay.take())
        else {
            return;
        };
        let peeked = ov.peeked();
        let action = match (hit, &mut ov) {
            (PickerHit::Row(n), Overlay::Picker(p)) => {
                p.select(Some(n));
                ov.key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            }
            _ => OverlayAction::Close,
        };
        self.overlay_done(id, ov, action, peeked);
    }

    /// A key from client `id`, through its overlay and key tables;
    /// `send-keys -K` gives keys here too.
    /// A key from client `id`'s terminal, or (`sent`) `send-keys -K`.
    pub(crate) fn client_key(&mut self, id: ClientId, ev: KeyEvent, sent: bool) {
        // A key is activity in the client's session, as tmux's
        // session_update_activity.
        if let Some(s) = self
            .clients
            .get(&id)
            .and_then(|c| c.att.as_ref())
            .and_then(|a| self.sessions.get_mut(&a.session))
        {
            s.activity = std::time::SystemTime::now();
        }
        // What a prompt's Tab completes from, gathered for a Tab alone.
        let completions = (ev.key == KeyCode::Tab).then(|| self.prompt_completions(id));
        // A prompt's keys, word separators and newest buffer as they are
        // now, as tmux reads them for each key.
        let prompt_env = self
            .clients
            .get(&id)
            .and_then(|c| c.att.as_ref())
            .filter(|a| matches!(a.overlay, Some(Overlay::Prompt(_))))
            .map(|a| {
                let opts = self.session_options(a.session);
                (
                    opts.status_keys == tmxr_config::ModeKeys::Vi,
                    opts.word_separators.clone(),
                    self.buffers.front().map(|b| b.data.clone()),
                )
            });
        let (extended_keys, extended_keys_format) =
            (self.extended_keys(), self.extended_keys_format());
        let read_only = self.client_read_only(id);
        let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
            return;
        };
        // A message lasts display-time or until a key is pressed, as in tmux;
        // otherwise it would hide a prompt being typed into. -N keeps it.
        if !att.message_keep && att.message.take().is_some() {
            att.dirty = true;
        }
        if let Some(mut ov) = att.overlay.take() {
            if let (Overlay::Prompt(p), Some((vi, separators, paste))) = (&mut ov, prompt_env) {
                (p.vi, p.separators, p.paste) = (vi, separators, paste);
                p.completions = completions;
            }
            let peeked = ov.peeked();
            let action = match &mut ov {
                // No key of a read-only client's reaches a popup's program,
                // nor ends it; one that has exited it may close.
                Overlay::Popup(p) if read_only && !p.exited => OverlayAction::Keep,
                Overlay::Popup(p) => p.key(&ev, extended_keys, extended_keys_format),
                _ => ov.key(&ev),
            };
            // A popup keeps a key its running program took.
            let popup = match &ov {
                Overlay::Popup(p) if !read_only && !p.exited && action == OverlayAction::Keep => {
                    Some(p.id)
                }
                _ => None,
            };
            // display-panes -N: the overlay stays and the key goes on.
            if action == OverlayAction::Pass {
                att.overlay = Some(ov);
            } else {
                self.overlay_done(id, ov, action, peeked);
                if let Some(popup) = popup
                    && !sent
                {
                    self.key_reached(id, &ev, super::releases::Reached::Popup(popup));
                }
                return;
            }
        }
        let key = Key::from_event(&ev);
        let session = att.session;
        let now = Instant::now();
        // The session's paste detection is its typists': a read-only
        // client's keys are not in it.
        if !read_only {
            let since = self
                .sessions
                .get_mut(&session)
                .and_then(|s| s.key_at.replace(now))
                .map(|t| now.duration_since(t));
            if !sent && !self.brackets_pastes(id) && self.assume_paste(session, since) {
                self.paste_key(id, session, &ev);
                return;
            }
        }
        let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
            return;
        };
        let repeating = att.repeat_until.is_some_and(|t| t > now);
        // prefix-timeout: a prefix table waited on too long gives the key
        // to the root table, unless it repeats a repeatable binding, as
        // tmux's `server_client_key_callback`.
        let timeout = self.cfg.prefix_timeout;
        let expired = timeout > 0
            && att.table == "prefix"
            && now.duration_since(att.table_at) > Duration::from_millis(timeout)
            && !(repeating && self.keys.lookup(&att.table, key).is_some_and(|b| b.repeat));
        let root = self.default_key_table(session);
        let Some(att) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) else {
            return;
        };
        let table = std::mem::replace(&mut att.table, root.clone());
        att.repeat_until = None;
        if expired {
            att.dirty = true;
        } else if table != root {
            att.dirty = true;
            if let Some(b) = self.keys.lookup(&table, key).cloned() {
                if !repeating || b.repeat {
                    let repeat_time = self.session_options(session).repeat_time;
                    if b.repeat
                        && let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut())
                    {
                        a.table.clone_from(&table);
                        a.repeat_until = Some(now + Duration::from_millis(repeat_time));
                    }
                    self.run_bind(id, &b.cmd, Some(ev));
                    return;
                }
            } else if !repeating {
                // As tmux's: an unbound key gets a second try in the default
                // table, and is not passed to the pane either way.
                if let Some(b) = self.keys.lookup(&root, key).cloned() {
                    self.run_bind(id, &b.cmd, Some(ev));
                }
                return;
            }
            // A non-repeatable key while repeating is handled as a fresh key.
        }
        if self.is_prefix(session, &key) {
            if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
                a.table = "prefix".into();
                a.table_at = now;
                a.dirty = true;
            }
            return;
        }
        let active = self.active_pane_of_session(session);
        let in_copy = active
            .and_then(|p| self.panes.get(&p))
            .is_some_and(|p| p.copy.is_some());
        if in_copy {
            // A count digit or the character a jump waits for goes to copy
            // mode itself, ahead of its key table.
            let pane = active.expect("copy mode is in the active pane");
            let emacs = self.emacs_keys(pane);
            if !read_only
                && let Some(p) = self.panes.get_mut(&pane)
                && p.copy.as_mut().is_some_and(|cm| cm.take_key(&ev, emacs))
            {
                let window = p.window;
                self.mark_window_dirty(window);
                return;
            }
            // Not bound in copy mode's table, the root table's bind runs,
            // as tmux's server_client_key_callback tries it after a mode's;
            // a key neither binds is not passed to the program.
            let bind = self
                .keys
                .lookup(self.copy_table(pane), key)
                .or_else(|| self.keys.lookup(&root, key))
                .cloned();
            if let Some(b) = bind {
                self.run_bind(id, &b.cmd, Some(ev));
            }
            return;
        }
        // Clock mode has no key table: the root table's binds run in it,
        // as tmux's server_client_key_callback finds no mode table.
        if let Some(b) = self.keys.lookup(&root, key).cloned() {
            self.run_bind(id, &b.cmd, Some(ev));
            return;
        }
        if let Some(p) = active
            && !read_only
            && !self.clock_takes_key(p, true)
        {
            self.client_key_to_pane(id, p, &ev, sent);
        }
    }

    /// A key from client `id` (`sent` by `send-keys -K`) to `pane` and its
    /// synchronized siblings, as [`Server::send_key_to_pane`]; one from
    /// the client's terminal is then held for its release
    /// ([`Server::key_reached`]).
    pub(super) fn client_key_to_pane(
        &mut self,
        id: ClientId,
        pane: PaneId,
        ev: &KeyEvent,
        sent: bool,
    ) {
        let targets = self.input_targets(pane);
        for &t in &targets {
            self.write_key(t, ev);
        }
        if !sent {
            self.key_reached(id, ev, super::releases::Reached::Panes(targets));
        }
    }

    /// Whether `pane` shows the clock, which then takes a key meant for its
    /// program, as tmux's window_pane_key gives a mode the key: one from a
    /// client ends the clock (window_clock_key), and one sent with no
    /// client behind it is dropped.
    pub(crate) fn clock_takes_key(&mut self, pane: PaneId, from_client: bool) -> bool {
        let Some(p) = self.panes.get_mut(&pane).filter(|p| p.clock) else {
            return false;
        };
        if from_client {
            p.clock = false;
            let window = p.window;
            self.mark_window_dirty(window);
        }
        true
    }

    /// Whether `id` is a read-only client, whose input reaches no pane.
    pub fn client_read_only(&self, id: ClientId) -> bool {
        self.clients.get(&id).is_some_and(super::Client::read_only)
    }

    /// Run a bind's command list for an attached client; errors become a
    /// status-line message.
    pub fn run_bind(&mut self, id: ClientId, cmd: &str, key: Option<KeyEvent>) {
        let ctx = self.bind_ctx(id, key);
        self.run_bind_ctx(id, &ctx, cmd);
    }

    /// The context of a bind client `id` runs now, for its active pane.
    fn bind_ctx(&self, id: ClientId, key: Option<KeyEvent>) -> Ctx {
        let session = self
            .clients
            .get(&id)
            .and_then(|c| c.att.as_ref())
            .map(|a| a.session);
        let pane = session.and_then(|s| self.active_pane_of_session(s));
        Ctx {
            pane,
            key,
            ..self.ctx_of(id)
        }
    }

    /// Run a bind's command list in `ctx`, reporting to client `id`.
    pub fn run_bind_ctx(&mut self, id: ClientId, ctx: &Ctx, cmd: &str) {
        self.live_state_dirty = true;
        let out = crate::cmds::run_string(self, ctx, cmd);
        self.report(id, ctx.authority.read_only(), &out);
    }

    /// Show what a command run for an attached client printed: an error in
    /// the status line, and command output in the active pane's view mode,
    /// as tmux's `cmdq_print` does. `by_read_only` is the authority of the
    /// list that printed, as `Self::show_caused` takes it.
    pub fn report(&mut self, id: ClientId, by_read_only: bool, out: &Outcome) {
        if !out.stderr.is_empty() {
            let msg = out.stderr.trim_end().to_owned();
            self.show_caused(id, by_read_only, msg);
        } else if !out.stdout.is_empty() {
            // View mode is on the pane, which others see: the output of a
            // read-only list or client shows on the client's own screen.
            let read_only = by_read_only || self.client_read_only(id);
            let pane = self
                .clients
                .get(&id)
                .and_then(|c| c.att.as_ref())
                .and_then(|a| self.active_pane_of_session(a.session))
                .filter(|_| !read_only);
            if let Some(pane) = pane {
                crate::copy::add_to_view(self, pane, &out.stdout);
            } else {
                let lines: Vec<String> = out.stdout.lines().map(str::to_owned).collect();
                if lines.len() == 1 {
                    self.show_caused(id, by_read_only, lines[0].clone());
                } else if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
                    a.overlay = Some(Overlay::text(lines));
                }
            }
        }
        self.mark_client_dirty(id);
    }

    /// A key taken as pasted text, as tmux's paste_key: to the session's
    /// active pane (and its synchronized siblings) as it is, unless the
    /// pane is in a mode or takes no input. Never a read-only client's.
    fn paste_key(&mut self, id: ClientId, session: SessionId, ev: &KeyEvent) {
        let Some(pane) = self.active_pane_of_session(session) else {
            return;
        };
        if self
            .panes
            .get(&pane)
            .is_none_or(|p| p.copy.is_some() || p.clock || p.input_off || p.dead.is_some())
        {
            return;
        }
        self.client_key_to_pane(id, pane, ev, false);
    }

    /// The `extended-keys` option.
    pub fn extended_keys(&self) -> tmxr_term::ExtendedKeys {
        tmxr_term::ExtendedKeys::from_option(&self.cfg.extended_keys)
    }

    /// The `extended-keys-format` option.
    pub fn extended_keys_format(&self) -> tmxr_term::ExtendedKeysFormat {
        tmxr_term::ExtendedKeysFormat::from_option(&self.cfg.extended_keys_format)
    }

    /// A terminal for a new pane or popup, under the `extended-keys`
    /// option as tmux's new screen, and `kitty-keys`.
    pub fn new_emulator(&self, rows: u16, cols: u16, history: usize) -> tmxr_term::Emulator {
        let mut emu = tmxr_term::Emulator::new(rows, cols, history);
        emu.set_extended_keys(self.extended_keys());
        emu.reset_keys();
        emu.set_kitty_keys(self.cfg.kitty_keys);
        emu
    }

    /// Give every pane's and popup's terminal the `kitty-keys` option at
    /// once: turned off, the flags programs pushed go now, not with their
    /// next output.
    pub fn apply_kitty_keys(&mut self) {
        let on = self.cfg.kitty_keys;
        for p in self.panes.values_mut() {
            p.emu.set_kitty_keys(on);
        }
        for c in self.clients.values_mut() {
            if let Some(a) = c.att.as_mut() {
                if let Some(Overlay::Popup(p)) = a.overlay.as_mut() {
                    p.emu.set_kitty_keys(on);
                }
                a.dirty = true;
            }
        }
    }

    /// Encode a key for a pane (and, with synchronize-panes, its siblings).
    pub fn send_key_to_pane(&mut self, pane: PaneId, ev: &KeyEvent) {
        for t in self.input_targets(pane) {
            self.write_key(t, ev);
        }
    }

    /// Encode a key for `pane` alone, as its program's modes ask.
    pub(super) fn write_key(&mut self, pane: PaneId, ev: &KeyEvent) {
        let (option, format) = (self.extended_keys(), self.extended_keys_format());
        if let Some(p) = self.panes.get_mut(&pane) {
            let bytes = encode_pty_key(ev, p.emu.input_modes(), option, format);
            if !bytes.is_empty() {
                let _ = p.pty.write(&bytes);
            }
        }
    }

    /// Type `text` into a pane as it is (`send-keys` words that name no
    /// key), and into its siblings with synchronize-panes, as tmux's.
    pub fn type_to_pane(&mut self, pane: PaneId, text: &str) {
        self.type_bytes_to_pane(pane, text.as_bytes());
    }

    /// Write `bytes` to a pane (and its synchronized siblings) as they are:
    /// [`Server::type_to_pane`], and `send-keys -H`.
    pub fn type_bytes_to_pane(&mut self, pane: PaneId, bytes: &[u8]) {
        for t in self.input_targets(pane) {
            if let Some(p) = self.panes.get_mut(&t) {
                let _ = p.pty.write(bytes);
            }
        }
    }

    pub fn paste_to_active(&mut self, session: SessionId, text: &str) {
        if let Some(p) = self.active_pane_of_session(session) {
            self.paste_to_pane(p, text);
        }
    }

    pub fn paste_to_pane(&mut self, pane: PaneId, text: &str) {
        for t in self.input_targets(pane) {
            if let Some(p) = self.panes.get_mut(&t) {
                let bytes = encode_paste(text, p.emu.input_modes());
                let _ = p.pty.write(&bytes);
            }
        }
    }

    /// The pane itself, plus, when it synchronizes input, its siblings that
    /// do too and can take it: not in a mode (copy or clock mode), not dead,
    /// and not hidden by a zoom (tmux's `window_pane_copy_key`).
    fn input_targets(&self, pane: PaneId) -> Vec<PaneId> {
        // A pane with its input off takes none, and gives none to its
        // synchronized siblings, as tmux's `window_pane_key`.
        let Some(wid) = self
            .panes
            .get(&pane)
            .filter(|p| !p.input_off)
            .map(|p| p.window)
        else {
            return Vec::new();
        };
        let synchronized = |p: PaneId| self.pane_options(p).synchronize_panes;
        match self.windows.get(&wid) {
            Some(w) if synchronized(pane) => {
                let takes_input = |p: PaneId| {
                    self.panes.get(&p).is_some_and(|q| {
                        q.copy.is_none() && !q.clock && q.dead.is_none() && !q.input_off
                    }) && (!w.zoomed || p == w.active)
                        && synchronized(p)
                };
                w.panes()
                    .into_iter()
                    .filter(|&p| p == pane || takes_input(p))
                    .collect()
            }
            _ => vec![pane],
        }
    }
}

/// Encode `ev` for a PTY as `modes` and `extended-keys` ask, converting
/// `C-h` and `C-j` to win32-input-mode sequences when `modes.conpty` is true
/// so ConPTY does not read them as Ctrl+Backspace and Ctrl+Enter.
pub fn encode_pty_key(
    ev: &KeyEvent,
    modes: tmxr_term::InputModes,
    extended_keys: tmxr_term::ExtendedKeys,
    extended_keys_format: tmxr_term::ExtendedKeysFormat,
) -> Vec<u8> {
    let bytes = encode_key(ev, modes, extended_keys, extended_keys_format);
    if modes.conpty
        && let Some(win32) = conpty_key(ev, &bytes)
    {
        return win32;
    }
    bytes
}

/// Whether `key` is not a key typed: a release, or a modifier key itself.
pub(super) fn not_typed(key: &KeyEvent) -> bool {
    key.kind == KeyEventKind::Release || is_modifier_key(key.key)
}

#[cfg(test)]
mod tests {
    use tmxr_proto::{
        Hello,
        TerminalInfo,
    };
    use ttyr::event::{
        KeyModifiers,
        MouseButton,
        MouseEvent,
        MouseEventKind,
    };

    use super::*;

    /// A server with client 1 attached to session 0, which does not exist:
    /// enough for input to reach the client's bookkeeping.
    fn attached() -> Server {
        let hello = Hello {
            protocol: tmxr_proto::PROTOCOL_VERSION,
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
        let (mut srv, _rx) = crate::server::testing::with_client(Some(hello));
        srv.attach(1, 0);
        srv
    }

    #[test]
    fn mouse_buttons_count_as_input_and_ignored_reports_do_not() {
        let press = |button| {
            TermEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(button),
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            })
        };
        let mut srv = attached();
        let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        let reset = |srv: &mut Server| {
            let att = srv.clients.get_mut(&1).unwrap().att.as_mut().unwrap();
            att.last_input = long_ago;
            att.away = true;
        };
        let seen = |srv: &Server| {
            let att = srv.clients[&1].att.as_ref().unwrap();
            (att.last_input != long_ago, !att.away)
        };
        for button in [MouseButton::Left, MouseButton::Back, MouseButton::Forward] {
            reset(&mut srv);
            srv.inputs(1, vec![press(button)]);
            assert_eq!(seen(&srv), (true, true), "{button:?}");
        }
        // Reports not on the allow-list are ignored and do not count as input.
        reset(&mut srv);
        srv.inputs(
            1,
            vec![TermEvent::Report(
                ttyr::event::Report::PrimaryDeviceAttributes(vec![]),
            )],
        );
        assert_eq!(seen(&srv), (false, false));
    }

    /// Client pixel dimensions from `TerminalInfo` and `ClientMsg::Resize`
    /// propagate to the window and pane emulator so `CSI 14 t` / `16 t` / `18 t`
    /// report the right dimensions.
    #[test]
    fn pixel_size_propagates_from_client_to_pane_emulator() {
        let hello = Hello {
            protocol: tmxr_proto::PROTOCOL_VERSION,
            version: String::new(),
            cwd: String::new(),
            pid: 0,
            env: Vec::new(),
            terminal: Some(TerminalInfo {
                cols: 80,
                rows: 24,
                xpixel: 800,
                ypixel: 480,
                term: "xterm-256color".into(),
                job_control: false,
                tty: String::new(),
                colour_answers: false,
            }),
        };
        let (mut srv, _rx) = crate::server::testing::with_client(Some(hello));
        let sid = srv
            .new_session(
                Some("px".into()),
                std::env::temp_dir(),
                crate::model::Environment::default(),
                None,
                None,
                (80, 23),
            )
            .unwrap();
        let pid = srv.active_pane_of_session(sid).unwrap();
        srv.attach(1, sid);
        assert_eq!(srv.panes[&pid].emu.cell_pixel_size(), (10, 20));
        let replies = srv
            .panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[14t\x1b[16t\x1b[18t");
        assert_eq!(replies, b"\x1b[4;460;800t\x1b[6;20;10t\x1b[8;23;80t");

        // Resizing with new pixel dimensions updates cell pixels and pane size.
        srv.resize_client(1, 100, 30, Some((1200, 720)));
        assert_eq!(srv.panes[&pid].emu.cell_pixel_size(), (12, 24));
        let replies = srv
            .panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\x1b[14t\x1b[16t\x1b[18t");
        assert_eq!(replies, b"\x1b[4;696;1200t\x1b[6;24;12t\x1b[8;29;100t");

        // A newly created window inherits the session's cell pixel size.
        let wid2 = srv
            .new_window(sid, None, None, None, None, &[], (100, 29), true)
            .unwrap();
        let pid2 = srv.windows[&wid2].active;
        assert_eq!(
            (srv.windows[&wid2].xpixel, srv.windows[&wid2].ypixel),
            (12, 24)
        );
        assert_eq!(srv.panes[&pid2].emu.cell_pixel_size(), (12, 24));
        let vars = crate::vars::Vars::for_pane(&srv, Some(pid2), Some(1));
        assert_eq!(
            tmxr_command::format::expand("#{window_cell_width}x#{window_cell_height}", &vars),
            "12x24"
        );
    }

    /// Output from a bound command (such as `list-keys`) opens view mode in
    /// the attached client's active pane rather than a text overlay.
    #[test]
    fn bound_command_output_opens_view_mode_in_active_pane() {
        let mut srv = attached();
        let sid = srv
            .new_session(
                Some("vw".into()),
                std::env::temp_dir(),
                crate::model::Environment::default(),
                None,
                None,
                (80, 23),
            )
            .unwrap();
        let pid = srv.active_pane_of_session(sid).unwrap();
        srv.attach(1, sid);
        srv.run_bind(1, "list-keys", None);
        assert!(
            srv.clients[&1].att.as_ref().unwrap().overlay.is_none(),
            "output should not use a text overlay"
        );
        let cm = srv.panes[&pid]
            .copy
            .as_ref()
            .expect("active pane should enter view mode");
        assert!(cm.view, "copy mode should be view mode");
        let text = srv.panes[&pid]
            .view
            .as_ref()
            .expect("view emulator should exist")
            .screen()
            .contents();
        assert!(
            text.contains("bind-key"),
            "view mode missing output: {text}"
        );
    }
}
