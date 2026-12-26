//! tmux's notification hooks that follow a change of state: a session or
//! window renamed, a session's current window or a window's active pane
//! changed, a window linked into or out of a session, a window's layout or
//! size changed, a pane entering or leaving a mode or getting a new title, a
//! client switching session or resizing.
//!
//! tmux fires these where each change is made. tmxr compares what it saw
//! after the last event ([`Watched`]) with the state now, once each event is
//! handled, so every path that makes a change fires its hook: a window
//! killed or a key binding moving the current window, an automatic rename.
//! What the hooks' own commands change is taken in without firing, as tmxr
//! fires no hook from a hook.
//!
//! Pane focus is brought up to date at the same moments
//! ([`Server::update_pane_focus`]).

use std::collections::{
    BTreeMap,
    BTreeSet,
};

use hjkl_layout::LayoutRect;

use crate::cmds::Ctx;
use crate::hooks::HookScope;
use crate::model::{
    ClientId,
    PaneId,
    SessionId,
    WindowId,
};
use crate::server::Server;

/// The state the notification hooks watch, as it was when last seen.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Watched {
    sessions: BTreeMap<SessionId, SessionSeen>,
    windows: BTreeMap<WindowId, WindowSeen>,
    panes: BTreeMap<PaneId, PaneSeen>,
    clients: BTreeMap<ClientId, ClientSeen>,
    marked: Option<PaneId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionSeen {
    name: String,
    current: Option<WindowId>,
    windows: BTreeSet<WindowId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowSeen {
    name: String,
    active: PaneId,
    size: (u16, u16),
    layout: Vec<(PaneId, LayoutRect)>,
    zoomed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PaneSeen {
    /// In a mode (copy or clock).
    in_mode: bool,
    title: Option<String>,
    size: (u16, u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientSeen {
    session: SessionId,
    size: (u16, u16),
    /// A popup or menu over its window ([`covered`]).
    covered: bool,
    /// Its terminal's focus, as last reported.
    focused: bool,
    /// A `command-prompt` overlay is open on this client.
    prompt: bool,
}

/// Whether a popup or menu covers what `a` shows, which takes its window's
/// focus, as tmux's `overlay_draw` (tmxr's pickers leave it).
fn covered(a: &crate::server::Attached) -> bool {
    matches!(
        a.overlay,
        Some(crate::overlay::Overlay::Popup(_) | crate::overlay::Overlay::Menu(_))
    )
}

impl Watched {
    /// What `srv` holds now.
    pub fn of(srv: &Server) -> Self {
        Self {
            sessions: srv
                .sessions
                .values()
                .map(|s| {
                    let seen = SessionSeen {
                        name: s.name.clone(),
                        current: s.current_window(),
                        windows: s.windows.values().copied().collect(),
                    };
                    (s.id, seen)
                })
                .collect(),
            windows: srv
                .windows
                .values()
                .map(|w| {
                    let seen = WindowSeen {
                        name: w.name.clone(),
                        active: w.active,
                        size: (w.cols, w.rows),
                        layout: crate::layout::pane_rects(&w.layout, w.cols, w.rows),
                        zoomed: w.zoomed,
                    };
                    (w.id, seen)
                })
                .collect(),
            panes: srv
                .panes
                .values()
                .map(|p| {
                    let seen = PaneSeen {
                        in_mode: p.copy.is_some() || p.clock,
                        title: p.emu.title().map(str::to_owned),
                        size: (p.rect.w, p.rect.h),
                    };
                    (p.id, seen)
                })
                .collect(),
            clients: srv
                .clients
                .values()
                .filter_map(|c| {
                    let a = c.att.as_ref()?;
                    let seen = ClientSeen {
                        session: a.session,
                        size: (a.cols, a.rows),
                        covered: covered(a),
                        focused: a.focused,
                        prompt: matches!(a.overlay, Some(crate::overlay::Overlay::Prompt(_))),
                    };
                    Some((c.id, seen))
                })
                .collect(),
            marked: srv.marked_pane(),
        }
    }
}

impl Server {
    /// Queue the hooks for what changed since [`Watched`] was last taken.
    /// Something new since then (a session just made, a client just
    /// attached) has hooks of its own and fires none of these.
    pub fn queue_changes(&mut self) {
        let now = Watched::of(self);
        let before = std::mem::replace(&mut self.watched, now.clone());
        let mut fired: Vec<(&'static str, HookScope, BTreeMap<String, String>)> = Vec::new();
        for (id, s) in &now.sessions {
            let Some(old) = before.sessions.get(id) else {
                continue;
            };
            let scope = HookScope {
                session: Some(*id),
                ..HookScope::default()
            };
            if old.name != s.name {
                let mut args = BTreeMap::new();
                args.insert("old_name".into(), old.name.clone());
                args.insert("new_name".into(), s.name.clone());
                fired.push(("session-renamed", scope, args));
            }
            if old.current != s.current {
                fired.push(("session-window-changed", scope, BTreeMap::new()));
            }
            for w in s.windows.difference(&old.windows) {
                fired.push((
                    "window-linked",
                    HookScope {
                        window: Some(*w),
                        ..scope
                    },
                    BTreeMap::new(),
                ));
            }
            for w in old.windows.difference(&s.windows) {
                fired.push((
                    "window-unlinked",
                    HookScope {
                        window: Some(*w),
                        ..scope
                    },
                    BTreeMap::new(),
                ));
            }
        }
        for (id, w) in &now.windows {
            let Some(old) = before.windows.get(id) else {
                continue;
            };
            let scope = HookScope {
                window: Some(*id),
                ..HookScope::default()
            };
            if old.name != w.name {
                let mut args = BTreeMap::new();
                args.insert("old_name".into(), old.name.clone());
                args.insert("new_name".into(), w.name.clone());
                fired.push(("window-renamed", scope, args));
            }
            if old.active != w.active {
                fired.push(("window-pane-changed", scope, BTreeMap::new()));
            }
            if old.layout != w.layout {
                fired.push(("window-layout-changed", scope, BTreeMap::new()));
            }
            if old.size != w.size {
                fired.push(("window-resized", scope, BTreeMap::new()));
            }
            if old.zoomed != w.zoomed {
                fired.push((
                    if w.zoomed {
                        "window-zoomed"
                    } else {
                        "window-unzoomed"
                    },
                    scope,
                    BTreeMap::new(),
                ));
            }
        }
        for (id, p) in &now.panes {
            let Some(old) = before.panes.get(id) else {
                continue;
            };
            let scope = HookScope {
                pane: Some(*id),
                ..HookScope::default()
            };
            if old.in_mode != p.in_mode {
                fired.push(("pane-mode-changed", scope, BTreeMap::new()));
                fired.push((
                    if p.in_mode {
                        "pane-mode-entered"
                    } else {
                        "pane-mode-exited"
                    },
                    scope,
                    BTreeMap::new(),
                ));
            }
            if old.title != p.title {
                let mut args = BTreeMap::new();
                args.insert("old_title".into(), old.title.clone().unwrap_or_default());
                args.insert("new_title".into(), p.title.clone().unwrap_or_default());
                fired.push(("pane-title-changed", scope, args));
            }
            if old.size != p.size {
                fired.push(("pane-resized", scope, BTreeMap::new()));
            }
        }
        if before.marked != now.marked {
            let scope = HookScope {
                pane: now.marked.or(before.marked),
                ..HookScope::default()
            };
            fired.push(("marked-pane-changed", scope, BTreeMap::new()));
        }
        for (name, scope, args) in fired {
            let ctx = Ctx {
                pane: self.scope_pane(scope),
                ..Ctx::default()
            };
            self.queue_hook_args(name, ctx, scope, args);
        }
        for (id, c) in &now.clients {
            let Some(old) = before.clients.get(id) else {
                continue;
            };
            let ctx = Ctx {
                client: Some(*id),
                ..Ctx::default()
            };
            if old.session != c.session {
                self.queue_hook("client-session-changed", ctx.clone(), HookScope::default());
            }
            if old.size != c.size {
                self.queue_hook("client-resized", ctx.clone(), HookScope::default());
            }
            if old.prompt != c.prompt {
                let pane = self.active_pane_of_session(c.session);
                let window = pane.and_then(|p| self.panes.get(&p)).map(|p| p.window);
                let scope = HookScope {
                    session: Some(c.session),
                    window,
                    pane,
                };
                let prompt_ctx = Ctx {
                    client: Some(*id),
                    pane,
                    ..Ctx::default()
                };
                self.queue_hook(
                    if c.prompt {
                        "pane-prompt-opened"
                    } else {
                        "pane-prompt-closed"
                    },
                    prompt_ctx,
                    scope,
                );
            }
        }
    }

    /// Bring each pane's focus up to date, as tmux's
    /// `window_pane_update_focus`: a pane is focused while it is the active
    /// pane of a window that a focused client shows with no popup or menu
    /// over it. A pane that gains or loses focus is told so (`CSI I` /
    /// `CSI O`) when its program asked for focus reports, and fires
    /// `pane-focus-in` / `pane-focus-out`.
    ///
    /// With `focus-events off` only the windows tmux looks at again are
    /// ([`Server::focus_checks`]), and only their active panes: a pane made
    /// active, or a window made current, is not told.
    pub fn update_pane_focus(&mut self) {
        let shown: BTreeSet<WindowId> = self
            .clients
            .values()
            .filter_map(|c| c.att.as_ref())
            .filter(|a| a.focused && !covered(a))
            .filter_map(|a| self.sessions.get(&a.session)?.current_window())
            .collect();
        let checked = (!self.cfg.focus_events).then(|| self.focus_checks());
        let mut changed = Vec::new();
        for p in self.panes.values_mut() {
            let active = self
                .windows
                .get(&p.window)
                .is_some_and(|w| w.active == p.id);
            if checked
                .as_ref()
                .is_some_and(|c| !active || !c.contains(&p.window))
            {
                continue;
            }
            let focused = p.dead.is_none() && shown.contains(&p.window) && active;
            if focused != p.focused {
                p.focused = focused;
                if p.emu.focus_reports() {
                    let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
                    let _ = p.pty.write(report);
                }
                changed.push((p.id, focused));
            }
        }
        for (pane, focused) in changed {
            let ctx = Ctx {
                pane: Some(pane),
                ..Ctx::default()
            };
            let hook = if focused {
                "pane-focus-in"
            } else {
                "pane-focus-out"
            };
            self.queue_hook(hook, ctx, HookScope::default());
        }
    }

    /// The windows whose focus tmux looks at again with `focus-events off`
    /// (`window_update_focus`), as seen since the last event: a client's
    /// old and new current window when it attached or switched session
    /// (server_client_set_session), its current window when a popup or menu
    /// opened or closed over it (server_client_set_overlay / _clear_overlay)
    /// or its terminal reported focus (tty_keys_next), and a window whose
    /// active pane went (window_lost_pane).
    fn focus_checks(&self) -> BTreeSet<WindowId> {
        let current = |s: SessionId| self.sessions.get(&s).and_then(|s| s.current_window());
        let mut checked = BTreeSet::new();
        for c in self.clients.values() {
            let Some(a) = c.att.as_ref() else {
                continue;
            };
            match self.watched.clients.get(&c.id) {
                Some(seen) if seen.session == a.session => {
                    if seen.covered != covered(a) || seen.focused != a.focused {
                        checked.extend(current(a.session));
                    }
                }
                seen => {
                    checked.extend(seen.and_then(|s| current(s.session)));
                    checked.extend(current(a.session));
                }
            }
        }
        for (wid, seen) in &self.watched.windows {
            if self.windows.contains_key(wid) && !self.panes.contains_key(&seen.active) {
                checked.insert(*wid);
            }
        }
        checked
    }

    /// The pane a hook's commands run for: the scope's pane, else its
    /// window's active pane, else its session's.
    fn scope_pane(&self, scope: HookScope) -> Option<PaneId> {
        scope
            .pane
            .or_else(|| {
                scope
                    .window
                    .and_then(|w| self.windows.get(&w))
                    .map(|w| w.active)
            })
            .or_else(|| scope.session.and_then(|s| self.active_pane_of_session(s)))
    }
}
