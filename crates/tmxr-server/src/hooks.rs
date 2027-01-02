//! tmux's hooks: commands run when something happens, set with `set-hook`.
//!
//! Each hook is an array of commands (`set-hook -a` appends), global (`-g`),
//! per session, per window (`-w`) or per pane (`-p`); an event runs the most
//! specific array it has: its pane's, else its window's, its session's, the
//! global one. Events
//! are queued where they happen and their hooks run once the server has
//! finished with the event that caused them, so a hook never runs inside a
//! half-done operation; a hook's own commands fire no further hooks.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::cmds::Ctx;
use crate::model::{
    ClientId,
    PaneId,
    SessionId,
    WindowId,
};
use crate::server::Server;

/// Hook name → its commands.
pub type HookTable = BTreeMap<String, Vec<String>>;

/// Monitor hook name (`@...`) → its subscription state (`set-hook -B`).
pub type MonitorTable = BTreeMap<String, MonitorHook>;

/// One target evaluated by a monitor hook: `(session, window, pane)`.
pub type MonitorTargetKey = (Option<SessionId>, Option<WindowId>, Option<PaneId>);

/// Which scope owns a monitor hook (`set-hook -B` is never inherited).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorScope {
    Global,
    Session(SessionId),
    Window(WindowId),
    Pane(PaneId),
}

/// A monitor hook registered with `set-hook -B name:what:format`.
#[derive(Debug, Clone)]
pub struct MonitorHook {
    pub name: String,
    pub what: String,
    pub format: String,
    pub true_only: bool,
    pub last_values: BTreeMap<MonitorTargetKey, String>,
    pub fire_count: u64,
    pub fire_time: Option<u64>,
}

/// Format values exposed during a hook run (`Server::hook_ctx`), during
/// `show-hooks [-B] -F`, and during `wait-for -E -F`.
#[derive(Debug, Clone, Default)]
pub struct HookFormat {
    pub name: Option<String>,
    pub client: Option<ClientId>,
    pub session: Option<SessionId>,
    pub window: Option<WindowId>,
    pub pane: Option<PaneId>,
    pub value: Option<String>,
    pub last: Option<String>,
    pub monitor_format: Option<String>,
    pub monitor_target: Option<String>,
    pub fire_count: Option<u64>,
    pub fire_time: Option<u64>,
    /// Event payload key/value arguments (`hooks_insert_event`).
    pub args: BTreeMap<String, String>,
}

impl HookFormat {
    /// Look up one of tmux 3.8's `hook*` format variables or an event payload
    /// argument.
    pub fn get_var(&self, srv: &Server, name: &str) -> Option<String> {
        match name {
            "hook" => self.name.clone(),
            "hook_client" => self.client.map(|c| client_label(srv, c)),
            "hook_fire_count" => self.fire_count.map(|n| n.to_string()),
            "hook_fire_time" => self.fire_time.map(|t| t.to_string()),
            "hook_last" => self.last.clone(),
            "hook_monitor_format" => self.monitor_format.clone(),
            "hook_monitor_target" => self.monitor_target.clone(),
            "hook_pane" => self.pane.map(|p| format!("%{p}")),
            "hook_session" => self.session.map(|s| format!("${s}")),
            "hook_session_name" => self
                .session
                .and_then(|s| srv.sessions.get(&s))
                .map(|s| s.name.clone()),
            "hook_value" => self.value.clone(),
            "hook_window" => self.window.map(|w| format!("@{w}")),
            "hook_window_index" => self
                .window
                .and_then(|w| {
                    let s = self.session.or_else(|| srv.session_of_window(w))?;
                    srv.sessions.get(&s)?.index_of(w)
                })
                .map(|i| i.to_string()),
            "hook_window_name" => self
                .window
                .and_then(|w| srv.windows.get(&w))
                .map(|w| w.name.clone()),
            _ => self.args.get(name).cloned(),
        }
    }
}

/// Parse `set-hook -B name:what:format` into `(name, what, format)`.
pub fn parse_monitor_spec(spec: &str) -> Result<(String, String, String), String> {
    let mut parts = spec.splitn(3, ':');
    let name = parts
        .next()
        .ok_or_else(|| format!("invalid monitor hook: {spec}"))?;
    if !is_user_hook(name) {
        return Err("monitor hook name must start with @".into());
    }
    let what = parts
        .next()
        .ok_or_else(|| format!("invalid monitor hook: {spec}"))?;
    let format = parts
        .next()
        .ok_or_else(|| format!("invalid monitor hook: {spec}"))?;
    validate_monitor_what(what)?;
    Ok((name.to_owned(), what.to_owned(), format.to_owned()))
}

/// Validate the `what` target specifier of a monitor hook (`refresh-client -B`
/// syntax: empty, `%*`, `@*`, `%N`, `@N`, or `$N`).
fn validate_monitor_what(what: &str) -> Result<(), String> {
    if what.is_empty() || what == "%*" || what == "@*" {
        return Ok(());
    }
    if let Some(rest) = what
        .strip_prefix('%')
        .or_else(|| what.strip_prefix('@'))
        .or_else(|| what.strip_prefix('$'))
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(());
    }
    Err(format!("invalid monitor target: {what}"))
}

/// Whether `name` is a user-defined `@` hook/event name.
pub fn is_user_hook(name: &str) -> bool {
    name.starts_with('@') && name.len() > 1
}

/// Details for a queued monitor hook firing.
struct MonitorFire {
    scope: MonitorScope,
    value: String,
    last: String,
    format: String,
    target: String,
    fire_count: u64,
    fire_time: u64,
}

/// A hook queued to run: its name, where its event happened, the command
/// that fired it, and any event payload key/value arguments.
pub struct Pending {
    name: String,
    ctx: Ctx,
    scope: HookScope,
    fired_by: Option<&'static str>,
    args: BTreeMap<String, String>,
    monitor: Option<MonitorFire>,
}

/// The named events tmxr fires, besides `after-<command>` for every command.
pub const EVENTS: &[&str] = &[
    "alert-activity",
    "alert-bell",
    "alert-silence",
    "client-active",
    "client-attached",
    "client-closed",
    "client-created",
    "client-dark-theme",
    "client-detached",
    "client-focus-in",
    "client-focus-out",
    "client-light-theme",
    "client-resized",
    "client-session-changed",
    "command-error",
    "marked-pane-changed",
    "pane-activity",
    "pane-bell",
    "pane-command-finished",
    "pane-command-started",
    "pane-created",
    "pane-died",
    "pane-exited",
    "pane-focus-in",
    "pane-focus-out",
    "pane-mode-changed",
    "pane-mode-entered",
    "pane-mode-exited",
    "pane-moved",
    "pane-prompt-closed",
    "pane-prompt-opened",
    "pane-resized",
    "pane-set-clipboard",
    "pane-shell-prompt",
    "pane-title-changed",
    "session-added-to-group",
    "session-closed",
    "session-created",
    "session-removed-from-group",
    "session-renamed",
    "session-window-changed",
    "window-closed",
    "window-created",
    "window-layout-changed",
    "window-linked",
    "window-pane-changed",
    "window-renamed",
    "window-resized",
    "window-unlinked",
    "window-unzoomed",
    "window-zoomed",
];

/// The hooks tmux 3.8 keeps with the window and pane options
/// (`OPTIONS_TABLE_PANE_HOOK`), in its table's order; the rest, and every
/// `after-` hook, it keeps with the session options.
pub const PANE_HOOKS: &[&str] = &[
    "pane-activity",
    "pane-bell",
    "pane-command-finished",
    "pane-command-started",
    "pane-created",
    "pane-died",
    "pane-exited",
    "pane-focus-in",
    "pane-focus-out",
    "pane-mode-changed",
    "pane-mode-entered",
    "pane-mode-exited",
    "pane-moved",
    "pane-prompt-closed",
    "pane-prompt-opened",
    "pane-resized",
    "pane-set-clipboard",
    "pane-shell-prompt",
    "pane-title-changed",
    "window-created",
    "window-closed",
    "window-layout-changed",
    "window-pane-changed",
    "window-renamed",
    "window-resized",
    "window-unzoomed",
    "window-zoomed",
];

/// The hooks tmux 3.8 keeps with the session options, in its table's order
/// (as its `show-hooks -g` lists them).
pub const TMUX_SESSION_HOOKS: &[&str] = &[
    "after-bind-key",
    "after-capture-pane",
    "after-copy-mode",
    "after-display-message",
    "after-display-panes",
    "after-kill-pane",
    "after-list-buffers",
    "after-list-clients",
    "after-list-keys",
    "after-list-panes",
    "after-list-sessions",
    "after-list-windows",
    "after-load-buffer",
    "after-lock-server",
    "after-new-session",
    "after-new-window",
    "after-paste-buffer",
    "after-pipe-pane",
    "after-refresh-client",
    "after-rename-session",
    "after-rename-window",
    "after-resize-pane",
    "after-resize-window",
    "after-save-buffer",
    "after-select-layout",
    "after-select-pane",
    "after-select-window",
    "after-send-keys",
    "after-set-buffer",
    "after-set-environment",
    "after-set-hook",
    "after-set-option",
    "after-show-environment",
    "after-show-messages",
    "after-show-options",
    "after-split-window",
    "after-swap-window",
    "after-unbind-key",
    "alert-activity",
    "alert-bell",
    "alert-silence",
    "client-active",
    "client-attached",
    "client-created",
    "client-closed",
    "client-detached",
    "client-focus-in",
    "client-focus-out",
    "client-resized",
    "client-session-changed",
    "client-light-theme",
    "client-dark-theme",
    "command-error",
    "marked-pane-changed",
    "session-closed",
    "session-created",
    "session-added-to-group",
    "session-renamed",
    "session-removed-from-group",
    "session-window-changed",
    "window-linked",
    "window-unlinked",
];

/// Whether `name` is a hook tmxr accepts (`EVENTS`, `after-<command>`, or a
/// user `@` hook).
pub fn known(name: &str) -> bool {
    is_user_hook(name)
        || EVENTS.contains(&name)
        || name
            .strip_prefix("after-")
            .is_some_and(|cmd| tmxr_command::lookup(cmd).is_ok_and(|c| c.name == cmd))
}

/// The global hooks the config's `[hooks]` sets, and an error for each name
/// tmxr does not fire (that one is left out).
pub fn from_config(cfg: &tmxr_config::Config) -> (HookTable, Vec<String>) {
    let mut errors = Vec::new();
    let mut table = HookTable::new();
    for (name, commands) in &cfg.hooks {
        if known(name) {
            table.insert(name.clone(), commands.clone());
        } else {
            errors.push(format!("hooks.{name}: unknown hook"));
        }
    }
    (table, errors)
}

/// Where an event happened, as far as it is known: whose hooks apply.
#[derive(Debug, Clone, Copy, Default)]
pub struct HookScope {
    pub session: Option<SessionId>,
    pub window: Option<WindowId>,
    pub pane: Option<PaneId>,
}

impl Server {
    /// Note that `name` happened, for its hooks to run after this event.
    /// `scope` is where, beyond what `ctx` says: a command's `-t` target,
    /// for its `after-` hook.
    pub fn queue_hook(&mut self, name: &str, ctx: Ctx, scope: HookScope) {
        self.queue_hook_args(name, ctx, scope, BTreeMap::new());
    }

    /// Like [`Server::queue_hook`], attaching event payload key/value
    /// arguments (`hooks_insert_event`; printed by `wait-for -E -v` and
    /// exposed to `wait-for -E -F` and hook formats).
    pub fn queue_hook_args(
        &mut self,
        name: &str,
        ctx: Ctx,
        scope: HookScope,
        args: BTreeMap<String, String>,
    ) {
        if !self.in_hook {
            // `after-<command>`'s command, else the one running as the
            // event happened.
            let fired_by = name
                .strip_prefix("after-")
                .and_then(|cmd| tmxr_command::lookup(cmd).ok())
                .map(|c| c.name)
                .or(self.running);
            self.pending_hooks.push(Pending {
                name: name.to_owned(),
                ctx,
                scope,
                fired_by,
                args,
                monitor: None,
            });
        }
    }

    /// Whether any monitor hook (`set-hook -B`) is installed in any scope.
    pub fn has_monitor_hooks(&self) -> bool {
        !self.monitor_hooks.is_empty()
            || self.sessions.values().any(|s| !s.monitor_hooks.is_empty())
            || self.windows.values().any(|w| !w.monitor_hooks.is_empty())
            || self.panes.values().any(|p| !p.monitor_hooks.is_empty())
    }

    /// Record the initial baseline values for a newly created/updated monitor
    /// hook so it only fires when the format output subsequently changes.
    pub fn seed_monitor_hook(&mut self, scope: MonitorScope, name: &str) {
        let Some((what, format)) = self
            .monitor_table(scope)
            .and_then(|t| t.get(name))
            .map(|m| (m.what.clone(), m.format.clone()))
        else {
            return;
        };
        let targets = self.monitor_targets(scope, &what);
        let values: Vec<(MonitorTargetKey, String)> = targets
            .into_iter()
            .map(|target| {
                let val = self.eval_monitor_format(target, &format);
                let store_key = if what.is_empty() {
                    (None, None, None)
                } else {
                    target
                };
                (store_key, val)
            })
            .collect();
        if let Some(m) = self.monitor_table_mut(scope).and_then(|t| t.get_mut(name)) {
            for (key, val) in values {
                m.last_values.insert(key, val);
            }
        }
    }

    /// Evaluate every installed monitor hook (`set-hook -B`) once a second and
    /// queue events for those whose format value changed (and is truthy when
    /// `-T` is set).
    pub fn tick_monitor_hooks(&mut self) {
        let mut scopes = Vec::new();
        if !self.monitor_hooks.is_empty() {
            scopes.push(MonitorScope::Global);
        }
        for (&sid, s) in &self.sessions {
            if !s.monitor_hooks.is_empty() {
                scopes.push(MonitorScope::Session(sid));
            }
        }
        for (&wid, w) in &self.windows {
            if !w.monitor_hooks.is_empty() {
                scopes.push(MonitorScope::Window(wid));
            }
        }
        for (&pid, p) in &self.panes {
            if !p.monitor_hooks.is_empty() {
                scopes.push(MonitorScope::Pane(pid));
            }
        }
        let now_unix = unix_now();
        for scope in scopes {
            let entries: Vec<(String, String, String, bool)> = self
                .monitor_table(scope)
                .map(|t| {
                    t.values()
                        .map(|m| {
                            (
                                m.name.clone(),
                                m.what.clone(),
                                m.format.clone(),
                                m.true_only,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            for (name, what, format, true_only) in entries {
                let targets = self.monitor_targets(scope, &what);
                let evaluated: Vec<(MonitorTargetKey, MonitorTargetKey, String)> = targets
                    .into_iter()
                    .map(|target| {
                        let val = self.eval_monitor_format(target, &format);
                        let store_key = if what.is_empty() {
                            (None, None, None)
                        } else {
                            target
                        };
                        (store_key, target, val)
                    })
                    .collect();
                let mut seen = std::collections::BTreeSet::new();
                let mut fires = Vec::new();
                if let Some(m) = self.monitor_table_mut(scope).and_then(|t| t.get_mut(&name)) {
                    for (store_key, target, new_val) in evaluated {
                        seen.insert(store_key);
                        match m.last_values.get(&store_key) {
                            None => {
                                m.last_values.insert(store_key, new_val);
                            }
                            Some(old_val) if old_val != &new_val => {
                                let last = old_val.clone();
                                m.last_values.insert(store_key, new_val.clone());
                                if !true_only || tmxr_command::format::truthy(&new_val) {
                                    m.fire_count += 1;
                                    m.fire_time = Some(now_unix);
                                    fires.push((target, new_val, last, m.fire_count, now_unix));
                                }
                            }
                            Some(_) => {}
                        }
                    }
                    m.last_values.retain(|k, _| seen.contains(k));
                }
                for ((session, window, pane), value, last, fire_count, fire_time) in fires {
                    let ctx = Ctx {
                        pane,
                        ..Ctx::default()
                    };
                    let hook_scope = HookScope {
                        session,
                        window,
                        pane,
                    };
                    let mut args = BTreeMap::new();
                    args.insert("value".into(), value.clone());
                    args.insert("last".into(), last.clone());
                    self.pending_hooks.push(Pending {
                        name: name.clone(),
                        ctx,
                        scope: hook_scope,
                        fired_by: None,
                        args,
                        monitor: Some(MonitorFire {
                            scope,
                            value,
                            last,
                            format: format.clone(),
                            target: what.clone(),
                            fire_count,
                            fire_time,
                        }),
                    });
                }
            }
        }
    }

    fn monitor_table(&self, scope: MonitorScope) -> Option<&MonitorTable> {
        match scope {
            MonitorScope::Global => Some(&self.monitor_hooks),
            MonitorScope::Session(s) => self.sessions.get(&s).map(|s| &s.monitor_hooks),
            MonitorScope::Window(w) => self.windows.get(&w).map(|w| &w.monitor_hooks),
            MonitorScope::Pane(p) => self.panes.get(&p).map(|p| &p.monitor_hooks),
        }
    }

    fn monitor_table_mut(&mut self, scope: MonitorScope) -> Option<&mut MonitorTable> {
        match scope {
            MonitorScope::Global => Some(&mut self.monitor_hooks),
            MonitorScope::Session(s) => self.sessions.get_mut(&s).map(|s| &mut s.monitor_hooks),
            MonitorScope::Window(w) => self.windows.get_mut(&w).map(|w| &mut w.monitor_hooks),
            MonitorScope::Pane(p) => self.panes.get_mut(&p).map(|p| &mut p.monitor_hooks),
        }
    }

    fn monitor_targets(&self, scope: MonitorScope, what: &str) -> Vec<MonitorTargetKey> {
        if what.is_empty() {
            return match scope {
                MonitorScope::Global => {
                    let sid = self.sessions.keys().next().copied();
                    let wid = sid.and_then(|s| self.sessions.get(&s)?.current_window());
                    let pid = wid.and_then(|w| self.windows.get(&w).map(|w| w.active));
                    vec![(sid, wid, pid)]
                }
                MonitorScope::Session(s) => {
                    let wid = self.sessions.get(&s).and_then(|s| s.current_window());
                    let pid = wid.and_then(|w| self.windows.get(&w).map(|w| w.active));
                    vec![(Some(s), wid, pid)]
                }
                MonitorScope::Window(w) => {
                    let sid = self.session_of_window(w);
                    let pid = self.windows.get(&w).map(|w| w.active);
                    vec![(sid, Some(w), pid)]
                }
                MonitorScope::Pane(p) => self
                    .panes
                    .get(&p)
                    .map(|pane| {
                        let wid = pane.window;
                        (self.session_of_window(wid), Some(wid), Some(p))
                    })
                    .into_iter()
                    .collect(),
            };
        }
        if what == "%*" {
            let scope_session = match scope {
                MonitorScope::Global => None,
                MonitorScope::Session(s) => Some(s),
                MonitorScope::Window(w) => self.session_of_window(w),
                MonitorScope::Pane(p) => self
                    .panes
                    .get(&p)
                    .and_then(|pane| self.session_of_window(pane.window)),
            };
            return self
                .panes
                .values()
                .filter_map(|p| {
                    let sid = self.session_of_window(p.window);
                    if scope_session.is_some() && sid != scope_session {
                        return None;
                    }
                    Some((sid, Some(p.window), Some(p.id)))
                })
                .collect();
        }
        if what == "@*" {
            let scope_session = match scope {
                MonitorScope::Global => None,
                MonitorScope::Session(s) => Some(s),
                MonitorScope::Window(w) => self.session_of_window(w),
                MonitorScope::Pane(p) => self
                    .panes
                    .get(&p)
                    .and_then(|pane| self.session_of_window(pane.window)),
            };
            return self
                .windows
                .values()
                .filter_map(|w| {
                    let sid = self.session_of_window(w.id);
                    if scope_session.is_some() && sid != scope_session {
                        return None;
                    }
                    Some((sid, Some(w.id), Some(w.active)))
                })
                .collect();
        }
        if let Some(id_str) = what.strip_prefix('%')
            && let Ok(pid) = id_str.parse::<PaneId>()
        {
            if let Some(p) = self.panes.get(&pid) {
                return vec![(self.session_of_window(p.window), Some(p.window), Some(pid))];
            }
            return Vec::new();
        }
        if let Some(id_str) = what.strip_prefix('@')
            && let Ok(wid) = id_str.parse::<WindowId>()
        {
            if let Some(w) = self.windows.get(&wid) {
                return vec![(self.session_of_window(wid), Some(wid), Some(w.active))];
            }
            return Vec::new();
        }
        if let Some(id_str) = what.strip_prefix('$')
            && let Ok(sid) = id_str.parse::<SessionId>()
        {
            if let Some(s) = self.sessions.get(&sid) {
                let wid = s.current_window();
                let pid = wid.and_then(|w| self.windows.get(&w).map(|w| w.active));
                return vec![(Some(sid), wid, pid)];
            }
            return Vec::new();
        }
        Vec::new()
    }

    fn eval_monitor_format(
        &self,
        (session, window, pane): MonitorTargetKey,
        format: &str,
    ) -> String {
        let vars = crate::vars::Vars {
            srv: self,
            session,
            window,
            pane,
            client: None,
            kind: crate::vars::Kind::of(session, window, pane),
        };
        tmxr_command::format::expand(format, &vars)
    }

    /// Commands for a monitor hook: looked up strictly in the scope where the
    /// monitor hook was created (not inherited).
    fn exact_scope_commands(&self, name: &str, scope: MonitorScope) -> Vec<String> {
        match scope {
            MonitorScope::Global => self.hooks.get(name),
            MonitorScope::Session(s) => self.sessions.get(&s).and_then(|s| s.hooks.get(name)),
            MonitorScope::Window(w) => self.windows.get(&w).and_then(|w| w.hooks.get(name)),
            MonitorScope::Pane(p) => self.panes.get(&p).and_then(|p| p.hooks.get(name)),
        }
        .cloned()
        .unwrap_or_default()
    }

    /// The commands `name` runs for an event at `scope`: the most specific
    /// table that has it.
    fn hook_commands(&self, name: &str, ctx: &Ctx, scope: HookScope) -> Vec<String> {
        let pane = scope.pane.or(ctx.pane);
        let window = scope
            .window
            .or_else(|| pane.and_then(|p| self.panes.get(&p)).map(|p| p.window));
        let session = scope
            .session
            .or_else(|| window.and_then(|w| self.session_of_window(w)))
            .or_else(|| crate::target::current_session(self, ctx));
        pane.and_then(|p| self.panes.get(&p))
            .and_then(|p| p.hooks.get(name))
            .or_else(|| {
                window
                    .and_then(|w| self.windows.get(&w))
                    .and_then(|w| w.hooks.get(name))
            })
            .or_else(|| {
                session
                    .and_then(|s| self.sessions.get(&s))
                    .and_then(|s| s.hooks.get(name))
            })
            .or_else(|| self.hooks.get(name))
            .cloned()
            .unwrap_or_default()
    }

    /// Run the hooks of everything queued, in order, and wake any `wait-for -E`
    /// waiters matching each event.
    pub fn run_pending_hooks(&mut self) {
        while !self.pending_hooks.is_empty() {
            for Pending {
                name,
                ctx,
                scope,
                fired_by,
                mut args,
                monitor,
            } in std::mem::take(&mut self.pending_hooks)
            {
                let pane = scope.pane.or(ctx.pane);
                let window = scope
                    .window
                    .or_else(|| pane.and_then(|p| self.panes.get(&p)).map(|p| p.window));
                let session = scope
                    .session
                    .or_else(|| window.and_then(|w| self.session_of_window(w)))
                    .or_else(|| crate::target::current_session(self, &ctx));
                // A hook's commands are the owner's, whoever's event fired
                // it, and stay so past a wait.
                let ctx = Ctx {
                    authority: crate::rights::Authority::Owner,
                    ..ctx
                };
                let client = ctx.client;

                // Populate standard tmux 3.8 event payload keys.
                args.entry("event".into()).or_insert_with(|| name.clone());
                if let Some(c) = client {
                    args.entry("client".into())
                        .or_insert_with(|| client_label(self, c));
                }
                if let Some(s) = session {
                    args.entry("session".into())
                        .or_insert_with(|| format!("${s}"));
                }
                if let Some(w) = window {
                    args.entry("window".into())
                        .or_insert_with(|| format!("@{w}"));
                    if let Some(idx) = session
                        .and_then(|s| self.sessions.get(&s))
                        .and_then(|s| s.index_of(w))
                    {
                        args.entry("window_index".into())
                            .or_insert_with(|| idx.to_string());
                    }
                }
                if let Some(p) = pane {
                    args.entry("pane".into()).or_insert_with(|| format!("%{p}"));
                }
                if let Some(cmd) = fired_by
                    && (name.starts_with("after-") || name == "command-error")
                {
                    args.entry("command".into())
                        .or_insert_with(|| cmd.to_owned());
                }

                let (fire_count, fire_time) = if let Some(m) = &monitor {
                    (m.fire_count, m.fire_time)
                } else {
                    let now_unix = unix_now();
                    let stats = self.hook_stats.entry(name.clone()).or_insert((0, now_unix));
                    stats.0 += 1;
                    stats.1 = now_unix;
                    *stats
                };

                let hook_fmt = HookFormat {
                    name: Some(name.clone()),
                    client,
                    session,
                    window,
                    pane,
                    value: monitor.as_ref().map(|m| m.value.clone()),
                    last: monitor.as_ref().map(|m| m.last.clone()),
                    monitor_format: monitor.as_ref().map(|m| m.format.clone()),
                    monitor_target: monitor.as_ref().map(|m| m.target.clone()),
                    fire_count: Some(fire_count),
                    fire_time: Some(fire_time),
                    args: args.clone(),
                };

                let commands = match &monitor {
                    Some(m) => self.exact_scope_commands(&name, m.scope),
                    None => self.hook_commands(&name, &ctx, scope),
                };

                self.in_hook = true;
                self.hook_fired_by = fired_by;
                self.hook_ctx = Some(hook_fmt.clone());
                for cmd in commands {
                    let line = if monitor.is_some() {
                        let vars = crate::vars::Vars {
                            srv: self,
                            session,
                            window,
                            pane,
                            client,
                            kind: crate::vars::Kind::of(session, window, pane),
                        };
                        tmxr_command::format::expand(&cmd, &vars)
                    } else {
                        cmd
                    };
                    let out = crate::cmds::run_string(self, &ctx, &line);
                    if !out.stderr.is_empty() {
                        self.log_message(format!("hook {name}: {}", out.stderr.trim_end()));
                    }
                }
                self.in_hook = false;
                self.hook_fired_by = None;
                self.hook_ctx = None;

                // Wake any `wait-for -E` waiters listening for this event.
                if self.waits.has_event_waiters(&name) {
                    let waiters = self.waits.take_event_waiters(&name);
                    let mut dump = String::new();
                    for (k, v) in &args {
                        let _ = writeln!(dump, "{k}={v}");
                    }
                    let mut remaining = Vec::new();
                    let mut woken = Vec::new();
                    for mut w in waiters {
                        if w.verbose {
                            w.output.push_str(&dump);
                        }
                        let matched = match &w.format {
                            None => true,
                            Some(fmt) => {
                                // The format is the waiting list's own.
                                let outer = self.read_only_run;
                                self.read_only_run = w.waiter.then.ctx.authority.read_only();
                                let base = crate::vars::Vars {
                                    srv: self,
                                    session,
                                    window,
                                    pane,
                                    client,
                                    kind: crate::vars::Kind::of(session, window, pane),
                                };
                                let hvars = crate::vars::HookVars {
                                    base,
                                    hook: &hook_fmt,
                                };
                                let expanded = tmxr_command::format::expand(fmt, &hvars);
                                self.read_only_run = outer;
                                tmxr_command::format::truthy(&expanded)
                            }
                        };
                        if matched {
                            w.waiter.output = w.output;
                            woken.push(w.waiter);
                        } else {
                            remaining.push(w);
                        }
                    }
                    self.waits.restore_event_waiters(&name, remaining);
                    for done in woken {
                        self.job_done(done);
                    }
                }
            }
        }
    }
}

fn client_label(srv: &Server, id: ClientId) -> String {
    srv.clients
        .get(&id)
        .and_then(|c| c.hello.as_ref()?.terminal.as_ref())
        .filter(|t| !t.tty.is_empty())
        .map_or_else(|| format!("client-{id}"), |t| t.tty.clone())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_hooks_are_global_and_unknown_names_are_errors() {
        let mut cfg = tmxr_config::defaults();
        cfg.hooks
            .insert("session-created".into(), vec!["new-window -d".into()]);
        cfg.hooks.insert(
            "after-split-window".into(),
            vec!["select-layout tiled".into()],
        );
        cfg.hooks
            .insert("no-such-hook".into(), vec!["kill-server".into()]);
        let (table, errors) = from_config(&cfg);
        assert_eq!(
            table.keys().map(String::as_str).collect::<Vec<_>>(),
            ["after-split-window", "session-created"]
        );
        assert_eq!(errors, ["hooks.no-such-hook: unknown hook"]);
    }

    const TMUX_38_HOOKS: &[&str] = &[
        "client-closed",
        "client-created",
        "marked-pane-changed",
        "pane-activity",
        "pane-bell",
        "pane-command-finished",
        "pane-command-started",
        "pane-created",
        "pane-mode-entered",
        "pane-mode-exited",
        "pane-moved",
        "pane-prompt-closed",
        "pane-prompt-opened",
        "pane-resized",
        "pane-shell-prompt",
        "session-added-to-group",
        "session-removed-from-group",
        "window-closed",
        "window-created",
        "window-unzoomed",
        "window-zoomed",
    ];

    fn hook_server() -> (Server, std::sync::mpsc::Receiver<tmxr_proto::ServerMsg>) {
        let (mut srv, rx) = crate::server::testing::with_client(Some(tmxr_proto::Hello {
            protocol: tmxr_proto::PROTOCOL_VERSION,
            version: String::new(),
            cwd: String::new(),
            pid: 0,
            env: Vec::new(),
            terminal: Some(tmxr_proto::TerminalInfo {
                cols: 80,
                rows: 24,
                xpixel: 0,
                ypixel: 0,
                term: "xterm-256color".into(),
                job_control: false,
                tty: String::new(),
                colour_answers: false,
            }),
        }));
        for &h in TMUX_38_HOOKS {
            assert!(known(h), "{h} should be known");
            srv.hooks
                .insert(h.to_owned(), vec![format!("set -ga @log '{h} '")]);
        }
        srv.settle();
        (srv, rx)
    }

    fn take_log(srv: &mut Server) -> Vec<String> {
        srv.settle();
        let val = crate::cmds::run_string(srv, &Ctx::owner(), "show -gv @log").stdout;
        let _ = crate::cmds::run_string(srv, &Ctx::owner(), "set -gu @log");
        val.split_whitespace().map(str::to_owned).collect()
    }

    fn run(srv: &mut Server, ctx: &Ctx, cmd: &str) {
        let out = crate::cmds::run_string(srv, ctx, cmd);
        assert_eq!(out.status, 0, "`{cmd}` failed: {}", out.stderr);
    }

    #[test]
    fn all_21_tmux_38_hooks_fire_on_their_events() {
        let (mut srv, _rx) = hook_server();

        // window-created & pane-created on new_session
        let s0 = srv
            .new_session(
                Some("s0".into()),
                std::path::PathBuf::from("."),
                crate::model::Environment::default(),
                Some("w0".into()),
                None,
                (80, 24),
            )
            .unwrap();
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "window-created"), "{log:?}");
        assert!(log.iter().any(|h| h == "pane-created"), "{log:?}");

        // client-created on attach
        srv.attach(1, s0);
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "client-created"), "{log:?}");

        let p0 = srv.active_pane_of_session(s0).unwrap();
        let ctx = Ctx {
            client: Some(1),
            pane: Some(p0),
            ..Ctx::owner()
        };

        // pane-created & pane-resized on split
        let p1 = srv
            .split(
                p0,
                true,
                false,
                false,
                None,
                std::path::PathBuf::from("."),
                None,
                &[],
                true,
            )
            .unwrap();
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-created"), "{log:?}");
        assert!(log.iter().any(|h| h == "pane-resized"), "{log:?}");

        // marked-pane-changed on select-pane -m and -M
        run(&mut srv, &ctx, "select-pane -m");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "marked-pane-changed"), "{log:?}");
        run(&mut srv, &ctx, "select-pane -M");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "marked-pane-changed"), "{log:?}");

        // window-zoomed & window-unzoomed on resize-pane -Z
        run(&mut srv, &ctx, "resize-pane -Z");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "window-zoomed"), "{log:?}");
        run(&mut srv, &ctx, "resize-pane -Z");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "window-unzoomed"), "{log:?}");

        // pane-mode-entered & pane-mode-exited on copy-mode / cancel
        run(&mut srv, &ctx, "copy-mode");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-mode-entered"), "{log:?}");
        run(&mut srv, &ctx, "send-keys -X cancel");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-mode-exited"), "{log:?}");

        // pane-prompt-opened & pane-prompt-closed on command-prompt
        run(&mut srv, &ctx, "command-prompt");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-prompt-opened"), "{log:?}");
        if let Some(att) = srv.clients.get_mut(&1).and_then(|c| c.att.as_mut()) {
            att.overlay = None;
        }
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-prompt-closed"), "{log:?}");

        // pane-moved on swap-pane, rotate-window, break-pane, join-pane
        run(&mut srv, &ctx, "swap-pane -D");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-moved"), "{log:?}");

        run(&mut srv, &ctx, "rotate-window");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-moved"), "{log:?}");

        run(&mut srv, &ctx, &format!("break-pane -d -s %{p1}"));
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-moved"), "{log:?}");
        assert!(log.iter().any(|h| h == "window-created"), "{log:?}");

        run(&mut srv, &ctx, &format!("join-pane -s %{p1} -t %{p0}"));
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-moved"), "{log:?}");
        assert!(log.iter().any(|h| h == "window-closed"), "{log:?}");

        // pane-activity, pane-bell, pane-shell-prompt, pane-command-started,
        // pane-command-finished from PTY output
        srv.pty_event(
            p0,
            tmxr_term::PtyEvent::Output(
                b"\x07\x1b]133;A\x07$ \x1b]133;C\x07hi\x1b]133;D;0\x07".to_vec(),
            ),
        );
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "pane-activity"), "{log:?}");
        assert!(log.iter().any(|h| h == "pane-bell"), "{log:?}");
        assert!(log.iter().any(|h| h == "pane-shell-prompt"), "{log:?}");
        assert!(log.iter().any(|h| h == "pane-command-started"), "{log:?}");
        assert!(log.iter().any(|h| h == "pane-command-finished"), "{log:?}");

        // window-created & window-closed on new_window / kill_window
        let w1 = srv
            .new_window(
                s0,
                None,
                Some("w1".into()),
                None,
                None,
                &[],
                (80, 24),
                false,
            )
            .unwrap();
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "window-created"), "{log:?}");
        srv.kill_window(w1);
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "window-closed"), "{log:?}");

        // session-added-to-group & session-removed-from-group
        let s1 = srv
            .new_session(
                Some("s1".into()),
                std::path::PathBuf::from("."),
                crate::model::Environment::default(),
                Some("g0".into()),
                None,
                (80, 24),
            )
            .unwrap();
        let _ = take_log(&mut srv);
        srv.join_group(s1, Some(s0), "s0");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "session-added-to-group"), "{log:?}");
        srv.kill_session(s1);
        let log = take_log(&mut srv);
        assert!(
            log.iter().any(|h| h == "session-removed-from-group"),
            "{log:?}"
        );

        // client-closed on detach
        srv.detach(1, "detached");
        let log = take_log(&mut srv);
        assert!(log.iter().any(|h| h == "client-closed"), "{log:?}");
    }

    #[test]
    fn show_hooks_preserves_tmux_38_table_order() {
        let (mut srv, _rx) = crate::server::testing::with_client(None);
        let global = crate::cmds::run_string(&mut srv, &Ctx::owner(), "show-hooks -g");
        assert_eq!(global.status, 0, "{}", global.stderr);
        let session_names: Vec<&str> = global.stdout.lines().collect();
        assert_eq!(session_names, TMUX_SESSION_HOOKS);

        let window = crate::cmds::run_string(&mut srv, &Ctx::owner(), "show-hooks -gw");
        assert_eq!(window.status, 0, "{}", window.stderr);
        let pane_names: Vec<&str> = window.stdout.lines().collect();
        assert_eq!(pane_names, PANE_HOOKS);
    }

    #[test]
    fn hook_event_arguments_and_user_events_populate_format_vars() {
        let (mut srv, _rx) = crate::server::testing::with_client(None);
        let s0 = srv
            .new_session(
                Some("s0".into()),
                std::path::PathBuf::from("."),
                crate::model::Environment::default(),
                Some("w0".into()),
                None,
                (80, 24),
            )
            .unwrap();
        let p0 = srv.active_pane_of_session(s0).unwrap();
        let ctx = Ctx {
            client: Some(1),
            pane: Some(p0),
            ..Ctx::owner()
        };
        srv.settle();

        run(
            &mut srv,
            &ctx,
            "set-hook -g session-renamed 'set -gF @sr \"h=#{hook}|s=#{hook_session}|sn=#{hook_session_name}|old=#{old_name}|new=#{new_name}\"'",
        );
        run(&mut srv, &ctx, "rename-session -t s0 s1");
        srv.settle();
        let sr = crate::cmds::run_string(&mut srv, &ctx, "show -gv @sr").stdout;
        assert_eq!(sr.trim(), "h=session-renamed|s=$0|sn=s1|old=s0|new=s1");

        run(
            &mut srv,
            &ctx,
            "set-hook -g window-renamed 'set -gF @wr \"h=#{hook}|w=#{hook_window}|wi=#{hook_window_index}|wn=#{hook_window_name}|old=#{old_name}|new=#{new_name}\"'",
        );
        run(&mut srv, &ctx, "rename-window -t s1:0 wnew");
        srv.settle();
        let wr = crate::cmds::run_string(&mut srv, &ctx, "show -gv @wr").stdout;
        assert_eq!(
            wr.trim(),
            "h=window-renamed|w=@0|wi=0|wn=wnew|old=w0|new=wnew"
        );

        // User @ events via set-hook -E.
        let bad = crate::cmds::run_string(&mut srv, &ctx, "set-hook -E plain");
        assert_ne!(bad.status, 0);
        assert!(bad.stderr.contains("must start with @"), "{}", bad.stderr);

        run(
            &mut srv,
            &ctx,
            "set-hook -g @ping 'set -gF @ev \"h=#{hook}|p=#{hook_pane}|w=#{hook_window}|s=#{hook_session}\"'",
        );
        run(&mut srv, &ctx, "set-hook -E @ping");
        srv.settle();
        let ev = crate::cmds::run_string(&mut srv, &ctx, "show -gv @ev").stdout;
        assert_eq!(ev.trim(), "h=@ping|p=%0|w=@0|s=$0");
    }

    #[test]
    fn monitor_hooks_fire_on_change_respect_true_only_and_do_not_inherit() {
        let (mut srv, _rx) = crate::server::testing::with_client(None);
        let s0 = srv
            .new_session(
                Some("s0".into()),
                std::path::PathBuf::from("."),
                crate::model::Environment::default(),
                Some("w0".into()),
                None,
                (80, 24),
            )
            .unwrap();
        let p0 = srv.active_pane_of_session(s0).unwrap();
        let ctx = Ctx {
            pane: Some(p0),
            ..Ctx::owner()
        };
        srv.settle();

        // Non-@ monitor name is rejected.
        let bad = crate::cmds::run_string(&mut srv, &ctx, "set-hook -g -B 'mon::#{@val}'");
        assert_ne!(bad.status, 0);
        assert!(bad.stderr.contains("must start with @"), "{}", bad.stderr);

        // Register a monitor hook with command; baseline is seeded so an
        // immediate tick with no change does not fire.
        run(
            &mut srv,
            &ctx,
            "set-hook -g -B '@mon::#{@val}' 'set -g @out \"#{hook}|#{hook_value}|#{hook_last}\"'",
        );
        let listed = crate::cmds::run_string(&mut srv, &ctx, "show-hooks -g -B").stdout;
        assert_eq!(listed.trim(), "@mon::#{@val}");

        srv.tick_monitor_hooks();
        srv.settle();
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "show -gv @out").status,
            0,
            "unchanged baseline must not fire"
        );

        // Changing @val fires the monitor hook on the next tick.
        run(&mut srv, &ctx, "set -g @val hello");
        srv.tick_monitor_hooks();
        srv.settle();
        let out = crate::cmds::run_string(&mut srv, &ctx, "show -gv @out").stdout;
        assert_eq!(out.trim(), "@mon|hello|");

        let fmt_out = crate::cmds::run_string(
            &mut srv,
            &ctx,
            "show-hooks -g -B -F '#{hook}|#{hook_monitor_target}|#{hook_monitor_format}|#{hook_fire_count}' @mon",
        )
        .stdout;
        assert_eq!(fmt_out.trim(), "@mon||#{@val}|1");

        // Switching active window does not re-seed an empty-`what` monitor
        // hook: changing #{window_name} fires immediately on the next tick.
        run(
            &mut srv,
            &ctx,
            "set-hook -g -B '@wmon::#{window_name}' 'set -g @wout \"#{hook}|#{hook_value}|#{hook_last}|#{hook_fire_count}\"'",
        );
        let w1 = srv
            .new_window(s0, None, Some("w1".into()), None, None, &[], (80, 24), true)
            .unwrap();
        srv.settle();
        srv.tick_monitor_hooks();
        srv.settle();
        assert_eq!(
            crate::cmds::run_string(&mut srv, &ctx, "show -gv @wout")
                .stdout
                .trim(),
            "@wmon|w1|w0|1"
        );
        // Monitor hook with `%*` prunes deleted panes from `last_values`.
        run(&mut srv, &ctx, "set-hook -g -B '@pmon:%*:#{pane_id}'");
        assert_eq!(srv.monitor_hooks["@pmon"].last_values.len(), 2);
        srv.kill_window(w1);
        srv.settle();
        srv.tick_monitor_hooks();
        assert_eq!(srv.monitor_hooks["@pmon"].last_values.len(), 1);

        // -T fires only when the new value is truthy.
        run(
            &mut srv,
            &ctx,
            "set-hook -g -T -B '@tr::#{@flag}' 'set -g @tr_out \"#{hook_value}|#{hook_last}\"'",
        );
        run(&mut srv, &ctx, "set -g @flag 0");
        srv.tick_monitor_hooks();
        srv.settle();
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "show -gv @tr_out").status,
            0,
            "falsy 0 must not fire -T"
        );
        run(&mut srv, &ctx, "set -g @flag 1");
        srv.tick_monitor_hooks();
        srv.settle();
        assert_eq!(
            crate::cmds::run_string(&mut srv, &ctx, "show -gv @tr_out")
                .stdout
                .trim(),
            "1|0"
        );
        run(&mut srv, &ctx, "set -g @flag 0");
        srv.tick_monitor_hooks();
        srv.settle();
        assert_eq!(
            crate::cmds::run_string(&mut srv, &ctx, "show -gv @tr_out")
                .stdout
                .trim(),
            "1|0",
            "falsy 0 again must not overwrite @tr_out"
        );

        // Monitor hooks are not inherited: a session-scoped monitor does not
        // run a global @noinh hook command.
        run(&mut srv, &ctx, "set-hook -g @noinh 'set -g @leaked yes'");
        run(&mut srv, &ctx, "set-hook -t s0 -B '@noinh::#{@v2}'");
        run(&mut srv, &ctx, "set -g @v2 changed");
        srv.tick_monitor_hooks();
        srv.settle();
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "show -gv @leaked").status,
            0,
            "session monitor must not inherit global command"
        );

        // Unset removes the monitor subscription.
        run(&mut srv, &ctx, "set-hook -g -u -B @mon");
        let after = crate::cmds::run_string(&mut srv, &ctx, "show-hooks -g -B @mon");
        assert_ne!(after.status, 0);
    }

    #[test]
    fn wait_for_event_verbose_and_format_filter() {
        let (mut srv, rx) = crate::server::testing::with_client(None);
        let s0 = srv
            .new_session(
                Some("s0".into()),
                std::path::PathBuf::from("."),
                crate::model::Environment::default(),
                Some("w0".into()),
                None,
                (80, 24),
            )
            .unwrap();
        let p0 = srv.active_pane_of_session(s0).unwrap();
        let ctx = Ctx {
            client: Some(1),
            pane: Some(p0),
            ..Ctx::owner()
        };
        srv.settle();

        // Start a `wait-for -E -v -F '#{==:#{new_name},match}' window-renamed`
        // command as client 1.
        let out = crate::cmds::run_line(
            &mut srv,
            &ctx,
            "wait-for -E -v -F '#{==:#{new_name},match}' window-renamed",
        );
        let job = out.job.expect("wait-for -E should yield a job");
        srv.start_job(
            job,
            crate::jobs::Then {
                ctx: ctx.clone(),
                reply: Some((1, crate::cmds::Outcome::default())),
            },
        );

        // wait-for -l -E lists the waiting client.
        let list = crate::cmds::run_string(&mut srv, &ctx, "wait-for -l -E window-renamed").stdout;
        assert_eq!(list.trim(), "client-1");

        // Non-matching rename: -v records payload, waiter stays parked.
        run(&mut srv, &ctx, "rename-window -t s0:0 nomatch");
        srv.settle();
        assert!(
            rx.try_recv().is_err(),
            "non-matching event must not wake -F"
        );

        // Matching rename: wakes waiter with both events' -v payloads.
        run(&mut srv, &ctx, "rename-window -t s0:0 match");
        srv.settle();
        let msg = rx.try_recv().expect("matching event should reply");
        let tmxr_proto::ServerMsg::CommandResult { status, stdout, .. } = msg else {
            panic!("expected CommandResult");
        };
        assert_eq!(status, 0);
        assert!(stdout.contains("event=window-renamed\n"), "{stdout}");
        assert!(stdout.contains("old_name=w0\n"), "{stdout}");
        assert!(stdout.contains("new_name=nomatch\n"), "{stdout}");
        assert!(stdout.contains("old_name=nomatch\n"), "{stdout}");
        assert!(stdout.contains("new_name=match\n"), "{stdout}");
    }

    #[test]
    fn wait_for_wake_preserves_buffered_verbose_output_and_rejects_bad_flags() {
        let (mut srv, rx) = crate::server::testing::with_client(None);
        let s0 = srv
            .new_session(
                Some("s0".into()),
                std::path::PathBuf::from("."),
                crate::model::Environment::default(),
                Some("w0".into()),
                None,
                (80, 24),
            )
            .unwrap();
        let p0 = srv.active_pane_of_session(s0).unwrap();
        let ctx = Ctx {
            client: Some(1),
            pane: Some(p0),
            ..Ctx::owner()
        };
        srv.settle();

        // wait-for -w -E preserves buffered -v output from prior non-matching events.
        let out = crate::cmds::run_line(
            &mut srv,
            &ctx,
            "wait-for -E -v -F '#{==:#{new_name},never}' window-renamed",
        );
        let job = out.job.expect("wait-for -E should yield a job");
        srv.start_job(
            job,
            crate::jobs::Then {
                ctx: ctx.clone(),
                reply: Some((1, crate::cmds::Outcome::default())),
            },
        );
        run(&mut srv, &ctx, "rename-window -t s0:0 buffered");
        srv.settle();
        assert!(rx.try_recv().is_err());
        run(&mut srv, &ctx, "wait-for -w client-1 -E window-renamed");
        let msg = rx.try_recv().expect("wait-for -w should wake waiter");
        let tmxr_proto::ServerMsg::CommandResult { status, stdout, .. } = msg else {
            panic!("expected CommandResult");
        };
        assert_eq!(status, 0);
        assert!(stdout.contains("new_name=buffered\n"), "{stdout}");

        // Mutually exclusive flags are rejected.
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "wait-for -E -S @x").status,
            0
        );
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "wait-for -v ch").status,
            0
        );
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "set-hook -E -R @x").status,
            0
        );
        assert_ne!(
            crate::cmds::run_string(&mut srv, &ctx, "set-hook -g -B '@x::1' -E").status,
            0
        );
    }
}
