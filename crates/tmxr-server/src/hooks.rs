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

use crate::cmds::Ctx;
use crate::model::{PaneId, SessionId, WindowId};
use crate::server::Server;

/// Hook name → its commands.
pub type HookTable = BTreeMap<String, Vec<String>>;

/// A hook queued to run: its name, where its event happened, and the
/// command that fired it.
pub struct Pending {
    name: String,
    ctx: Ctx,
    scope: HookScope,
    fired_by: Option<&'static str>,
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

/// Whether `name` is a hook tmxr fires.
pub fn known(name: &str) -> bool {
    EVENTS.contains(&name)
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
            });
        }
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

    /// Run the hooks of everything queued, in order.
    pub fn run_pending_hooks(&mut self) {
        while !self.pending_hooks.is_empty() {
            for Pending {
                name,
                ctx,
                scope,
                fired_by,
            } in std::mem::take(&mut self.pending_hooks)
            {
                let commands = self.hook_commands(&name, &ctx, scope);
                self.in_hook = true;
                self.hook_fired_by = fired_by;
                for cmd in commands {
                    let out = crate::cmds::run_string(self, &ctx, &cmd);
                    if !out.stderr.is_empty() {
                        self.log_message(format!("hook {name}: {}", out.stderr.trim_end()));
                    }
                }
                self.in_hook = false;
                self.hook_fired_by = None;
            }
        }
    }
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
        let val = crate::cmds::run_string(srv, &Ctx::default(), "show -gv @log").stdout;
        let _ = crate::cmds::run_string(srv, &Ctx::default(), "set -gu @log");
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
            ..Ctx::default()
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
        let global = crate::cmds::run_string(&mut srv, &Ctx::default(), "show-hooks -g");
        assert_eq!(global.status, 0, "{}", global.stderr);
        let session_names: Vec<&str> = global.stdout.lines().collect();
        assert_eq!(session_names, TMUX_SESSION_HOOKS);

        let window = crate::cmds::run_string(&mut srv, &Ctx::default(), "show-hooks -gw");
        assert_eq!(window.status, 0, "{}", window.stderr);
        let pane_names: Vec<&str> = window.stdout.lines().collect();
        assert_eq!(pane_names, PANE_HOOKS);
    }
}
