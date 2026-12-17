//! Starting, splitting and closing panes, and their PTY events.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hjkl_layout::{LayoutTree, SplitDir};
use tmxr_term::{Pty, PtyEvent, Query, SpawnSpec};
use tracing::debug;

use super::{ChildEnv, Event, Server, SplitSize};

/// How long a dead pane's output must be quiet before its
/// `remain-on-exit-format` line is written, where no end of output tells
/// sooner (ConPTY ends it only when the console closes).
const DEAD_LINE_QUIET: Duration = Duration::from_millis(100);
use crate::model::{Pane, PaneId, SessionId, WindowId};
use crate::pane_io::{HolderClient, PaneIo};

/// A program [`Server::start_pty`] started.
pub struct Started {
    pub pty: Pty,
    pub output: crate::output::OutputHandle,
    /// Which start this is, to tell its events from a previous one's.
    pub spawn: u64,
    /// The directory it started in.
    pub cwd: PathBuf,
}

/// A pane backend ([`PaneIo::Direct`] or [`PaneIo::Holder`]) started for a pane.
struct StartedPaneIo {
    pty: PaneIo,
    output: crate::output::OutputHandle,
    spawn: u64,
    cwd: PathBuf,
}

impl Server {
    /// What a new pane runs: `argv`, else `session`'s `default-command`,
    /// else the shell, as tmux's `spawn_pane`. A respawned pane keeps its own
    /// command and does not come here.
    pub fn new_pane_argv(&self, session: SessionId, argv: Vec<String>) -> Vec<String> {
        if !argv.is_empty() {
            return argv;
        }
        let command = self.session_options(session).default_command.clone();
        if command.is_empty() {
            Vec::new()
        } else {
            vec![command]
        }
    }

    /// Start a pane running `argv`, or with `argv` None an empty one (no
    /// program; its cursor hidden, as tmux's PANE_EMPTY).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_pane(
        &mut self,
        pid: PaneId,
        window: WindowId,
        session: SessionId,
        argv: Option<&[String]>,
        cwd: PathBuf,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> Result<(), String> {
        let cell_pixels = self
            .windows
            .get(&window)
            .map_or((0, 0), |w| (w.xpixel, w.ypixel));
        let started = match argv {
            Some(argv) => {
                self.start_pane_io(pid, session, argv, true, cwd, env, cols, rows, cell_pixels)?
            }
            None => {
                let spawn = self.next_spawn;
                self.next_spawn += 1;
                self.next_pane = self.next_pane.max(pid + 1);
                StartedPaneIo {
                    pty: PaneIo::empty(),
                    output: crate::output::OutputHandle::default(),
                    spawn,
                    cwd,
                }
            }
        };
        let empty = argv.is_none();
        let argv = argv.unwrap_or_default();
        let history_limit = self.session_options(session).history_limit;
        let mut emu = self.new_emulator(rows.max(1), cols.max(1), history_limit);
        emu.set_cell_pixel_size(cell_pixels.0, cell_pixels.1);
        emu.set_passthrough_supported(started.pty.bundled_conpty());
        self.panes.insert(
            pid,
            Pane {
                id: pid,
                window,
                pty: started.pty,
                emu,
                rect: hjkl_layout::LayoutRect::new(0, 0, cols, rows),
                start_cwd: started.cwd,
                copy: None,
                saved_copy: None,
                last_search: None,
                spawn: started.spawn,
                argv: argv.to_vec(),
                dead: None,
                dead_time: None,
                dead_signal: None,
                dead_line_at: None,
                clock: false,
                view: None,
                input_off: false,
                focused: false,
                output: started.output,
                pipe: None,
                holder_piping: false,
                hooks: crate::hooks::HookTable::new(),
                options: tmxr_config::OwnOptions::default(),
                scrollbar_shown_until: None,
            },
        );
        if empty && let Some(p) = self.panes.get_mut(&pid) {
            p.emu.process(b"\x1b[?25l");
        }
        Ok(())
    }

    /// Show `bytes` in empty pane `pid` as if a program printed them, each
    /// newline starting a line as tmux's MODE_CRLF does for an empty pane
    /// (`split-window -I`, `display-message -I`).
    pub fn feed_empty_pane(&mut self, pid: PaneId, bytes: &[u8]) -> Result<(), String> {
        let p = self.panes.get_mut(&pid).ok_or("no such pane")?;
        if !p.pty.is_empty() {
            return Err("pane is not empty".into());
        }
        let mut text = Vec::with_capacity(bytes.len());
        for &b in bytes {
            if b == b'\n' {
                text.push(b'\r');
            }
            text.push(b);
        }
        // Answers to queries in it go nowhere: an empty pane has no program.
        drop(p.emu.process(&text));
        let window = p.window;
        self.mark_window_dirty(window);
        Ok(())
    }

    /// The environment a child of the server starts in for `session`, as
    /// tmux's `environ_for_session`: the server's own with the global
    /// changes and the session's over it, `TERM` from `default-terminal`,
    /// and `TMXR` naming this server and the session.
    pub fn child_env(&self, session: Option<SessionId>) -> ChildEnv {
        let layered = session
            .and_then(|s| self.sessions.get(&s))
            .map_or_else(|| self.global_env.clone(), |s| s.env.over(&self.global_env));
        let mut env = ChildEnv::default();
        for (k, v) in layered.iter() {
            match v {
                Some(v) => env.set.push((k.to_owned(), v.to_owned())),
                None => env.remove.push(k.to_owned()),
            }
        }
        env.set.push((
            "TERM".into(),
            crate::util::pane_term(&self.cfg.default_terminal),
        ));
        env.set.push((
            tmxr_proto::socket::ENV_TMXR.into(),
            tmxr_proto::socket::format_tmxr_env_with_instance(
                &self.endpoint,
                self.pid,
                self.instance_id,
                session,
            ),
        ));
        env
    }

    #[allow(clippy::too_many_arguments)]
    fn build_spawn_spec(
        &self,
        pid: PaneId,
        session: SessionId,
        argv: &[String],
        login: bool,
        cwd: PathBuf,
        extra_env: &[(String, String)],
        cols: u16,
        rows: u16,
        cell_pixels: (u16, u16),
    ) -> (SpawnSpec, PathBuf) {
        let ChildEnv {
            set: mut env,
            remove: env_remove,
        } = self.child_env(Some(session));
        env.push(("COLORTERM".into(), "truecolor".into()));
        env.push((tmxr_proto::socket::ENV_TMXR_PANE.into(), format!("%{pid}")));
        env.extend(extra_env.iter().cloned());
        let shell = self
            .session_options(session)
            .default_shell
            .clone()
            .filter(|s| !s.is_empty());
        let login_shell = login && argv.is_empty();
        let argv = if argv.is_empty() {
            shell.map(|s| vec![s]).unwrap_or_default()
        } else if argv.len() == 1 && argv[0].contains(' ') {
            crate::util::shell_command(&argv[0], shell.as_deref())
        } else {
            argv.to_vec()
        };
        let cwd = if cwd.is_dir() {
            cwd
        } else {
            crate::util::home_dir()
        };
        let spec = SpawnSpec {
            argv,
            cwd: Some(cwd.clone()),
            env,
            env_remove,
            rows,
            cols,
            pixel_width: cols.saturating_mul(cell_pixels.0),
            pixel_height: rows.saturating_mul(cell_pixels.1),
            login_shell,
        };
        (spec, cwd)
    }

    pub(crate) fn holder_orphan_timeout_ms(&self) -> Option<u64> {
        self.cfg
            .pane_holder_timeout
            .map(|secs| secs.saturating_mul(1000))
    }

    #[allow(clippy::too_many_arguments)]
    fn start_pane_io(
        &mut self,
        pid: PaneId,
        session: SessionId,
        argv: &[String],
        login: bool,
        cwd: PathBuf,
        extra_env: &[(String, String)],
        cols: u16,
        rows: u16,
        cell_pixels: (u16, u16),
    ) -> Result<StartedPaneIo, String> {
        if !self.cfg.pane_holders {
            let started = self.start_pty(
                pid,
                session,
                argv,
                login,
                cwd,
                extra_env,
                cols,
                rows,
                cell_pixels,
            )?;
            return Ok(StartedPaneIo {
                pty: PaneIo::Direct(started.pty),
                output: started.output,
                spawn: started.spawn,
                cwd: started.cwd,
            });
        }
        let (spec, cwd) = self.build_spawn_spec(
            pid,
            session,
            argv,
            login,
            cwd,
            extra_env,
            cols,
            rows,
            cell_pixels,
        );
        let spawn = self.next_spawn;
        self.next_spawn += 1;
        let output = crate::output::OutputHandle::default();
        let req = spawn_request_from_spec(spec, spawn, pid);
        let holder = HolderClient::spawn_new(
            &self.endpoint,
            pid,
            self.holder_token,
            self.holder_orphan_timeout_ms(),
            req,
            Arc::clone(&output.0),
            self.events.clone(),
        )?;
        self.next_pane = self.next_pane.max(pid + 1);
        Ok(StartedPaneIo {
            pty: PaneIo::Holder(holder),
            output,
            spawn,
            cwd,
        })
    }

    /// Start `argv` (the default shell when empty, a shell command line when
    /// one word with spaces) on a PTY whose events arrive as pane `pid`'s,
    /// in `session`'s environment plus `extra_env`. With `login`, an empty
    /// `argv` starts the shell as a login shell, as tmux starts a pane given
    /// no command (a popup's shell is not one).
    #[allow(clippy::too_many_arguments)]
    pub fn start_pty(
        &mut self,
        pid: PaneId,
        session: SessionId,
        argv: &[String],
        login: bool,
        cwd: PathBuf,
        extra_env: &[(String, String)],
        cols: u16,
        rows: u16,
        cell_pixels: (u16, u16),
    ) -> Result<Started, String> {
        let (spec, cwd) = self.build_spawn_spec(
            pid,
            session,
            argv,
            login,
            cwd,
            extra_env,
            cols,
            rows,
            cell_pixels,
        );
        let events = self.events.clone();
        let spawn = self.next_spawn;
        self.next_spawn += 1;
        let output = crate::output::OutputHandle::default();
        let queue = Arc::clone(&output.0);
        let sink: Arc<dyn Fn(PtyEvent) + Send + Sync> = Arc::new(move |e| {
            let ev = match e {
                PtyEvent::Output(bytes) if queue.push(&bytes) => Event::PtyOutput(pid, spawn),
                PtyEvent::Output(_) => return,
                other => Event::Pty(pid, spawn, other),
            };
            let _ = events.send(ev);
        });
        let pty = Pty::spawn(&spec, sink).map_err(|e| format!("could not start pane: {e}"))?;
        self.next_pane = self.next_pane.max(pid + 1);
        Ok(Started {
            pty,
            output,
            spawn,
            cwd,
        })
    }

    /// tmux's `remain-on-exit-format` line for a pane kept dead
    /// (server_destroy_pane): expanded for the pane and written into its
    /// screen after a linefeed at the bottom, in the default style and cut
    /// at the pane's width, its cursor then hidden. An empty format writes
    /// nothing.
    fn write_dead_line(&mut self, pid: PaneId) {
        let Some(p) = self.panes.get_mut(&pid) else {
            return;
        };
        if p.dead_line_at.take().is_none() {
            return;
        }
        let window = p.window;
        self.mark_window_dirty(window);
        let format = self.pane_options(pid).remain_on_exit_format.clone();
        if format.is_empty() {
            return;
        }
        let vars = crate::vars::Vars::for_pane(self, Some(pid), None);
        let text = tmxr_command::format::expand(&format, &vars);
        let Some(p) = self.panes.get_mut(&pid) else {
            return;
        };
        let (rows, cols) = tmxr_term::screen_size(p.emu.screen());
        let mut bytes = format!("\x1b[r\x1b[{rows};1H\n").into_bytes();
        bytes.extend(crate::backend::styled_bytes(&text, cols));
        bytes.extend(b"\x1b[0m\x1b[?25l");
        p.emu.process(&bytes);
    }

    /// `respawn-pane -k`: end the pane's program and start `argv` (else the
    /// command it was started with) in its place, keeping its id and cell;
    /// `env` is added to its environment (`-e`).
    pub fn respawn_pane(
        &mut self,
        pid: PaneId,
        argv: Vec<String>,
        cwd: Option<PathBuf>,
        env: &[(String, String)],
    ) -> Result<(), String> {
        let p = self.panes.get(&pid).ok_or("no such pane")?;
        let (wid, rect) = (p.window, p.rect);
        let argv = if argv.is_empty() {
            p.argv.clone()
        } else {
            argv
        };
        let cwd = cwd.unwrap_or_else(|| p.start_cwd.clone());
        let session = self.session_of_window(wid).ok_or("window has no session")?;
        // What belongs to the pane, not its program, stays with it, as tmux
        // keeps the same pane for the new program: its hooks and options,
        // its input turned off, its pipe, its last search and its screen,
        // made ready for the new program with the history kept.
        let mut old = self.panes.remove(&pid).ok_or("no such pane")?;
        self.commands.remove(&pid);

        if self.cfg.pane_holders
            && let PaneIo::Holder(mut holder) = old.pty
        {
            let cell_pixels = self
                .windows
                .get(&wid)
                .map_or((0, 0), |w| (w.xpixel, w.ypixel));
            let (spec, start_cwd) = self.build_spawn_spec(
                pid,
                session,
                &argv,
                true,
                cwd,
                env,
                rect.w,
                rect.h,
                cell_pixels,
            );
            let spawn = self.next_spawn;
            self.next_spawn += 1;
            let output = crate::output::OutputHandle::default();
            let req = spawn_request_from_spec(spec, spawn, pid);
            if let Err(e) = holder.respawn(
                self.holder_token,
                self.holder_orphan_timeout_ms(),
                req,
                Arc::clone(&output.0),
                self.events.clone(),
            ) {
                let _ = holder.close();
                self.remove_pane_from_window(wid, pid);
                return Err(e);
            }
            old.holder_piping = holder.initial_piping();
            old.pty = PaneIo::Holder(holder);
            old.spawn = spawn;
            old.argv = argv;
            old.start_cwd = start_cwd;
            old.output = output;
            old.dead = None;
            old.dead_time = None;
            old.dead_signal = None;
            old.dead_line_at = None;
            old.clock = false;
            old.view = None;
            old.copy = None;
            old.saved_copy = None;
            old.emu.reinit();
            old.emu.set_passthrough_supported(old.pty.bundled_conpty());
            self.panes.insert(pid, old);
            self.relayout(wid);
            return Ok(());
        }

        let _ = old.pty.kill();
        if let Err(e) = self.spawn_pane(pid, wid, session, Some(&argv), cwd, env, rect.w, rect.h) {
            // The old program is gone: take its cell out of the layout too.
            self.remove_pane_from_window(wid, pid);
            return Err(e);
        }
        if let Some(p) = self.panes.get_mut(&pid) {
            p.hooks = old.hooks;
            p.options = old.options;
            p.input_off = old.input_off;
            p.pipe = old.pipe;
            p.last_search = old.last_search;
            p.emu = old.emu;
            p.emu.reinit();
            p.emu.set_passthrough_supported(p.pty.bundled_conpty());
        }
        self.relayout(wid);
        Ok(())
    }

    /// Split `target` and start a new pane. `horizontal` is tmux's `-h`
    /// (side by side); `before` is `-b`; `full` is `-f` (the whole window
    /// splits, not the target); `size` is the new pane's cells; `argv` None
    /// makes an empty pane; `env` is added to its environment (`-e`).
    #[allow(clippy::too_many_arguments)]
    pub fn split(
        &mut self,
        target: PaneId,
        horizontal: bool,
        before: bool,
        full: bool,
        size: Option<SplitSize>,
        cwd: PathBuf,
        argv: Option<Vec<String>>,
        env: &[(String, String)],
        focus: bool,
    ) -> Result<PaneId, String> {
        let wid = self.panes.get(&target).ok_or("no such pane")?.window;
        let (new, close) = self.split_pane(
            target, horizontal, before, full, size, cwd, argv, env, focus,
        )?;
        if close {
            self.close_failed_split(wid, new);
        }
        Ok(new)
    }

    /// Like [`Server::split`], but when the program cannot start and
    /// `remain-on-exit` is off, leaves the dead pane in place and returns
    /// `(new, true)` so the caller can expand `split-window -P` formats before
    /// calling [`Server::close_failed_split`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn split_pane(
        &mut self,
        target: PaneId,
        horizontal: bool,
        before: bool,
        full: bool,
        size: Option<SplitSize>,
        cwd: PathBuf,
        argv: Option<Vec<String>>,
        env: &[(String, String)],
        focus: bool,
    ) -> Result<(PaneId, bool), String> {
        let wid = self.panes.get(&target).ok_or("no such pane")?.window;
        let session = self.session_of_window(wid).ok_or("window has no session")?;
        let argv = argv.map(|argv| self.new_pane_argv(session, argv));
        let new = self.next_pane;
        self.insert_leaf(target, new, horizontal, before, full, size)?;
        let win = self.windows.get_mut(&wid).ok_or("no such window")?;
        let rects = crate::layout::pane_rects(&win.layout, win.cols, win.rows);
        let r = rects
            .iter()
            .find(|(p, _)| *p == new)
            .map(|(_, r)| *r)
            .unwrap_or_default();
        if let Err(e) = self.spawn_pane(
            new,
            wid,
            session,
            argv.as_deref(),
            cwd.clone(),
            env,
            r.w,
            r.h,
        ) {
            // Match tmux: a split whose program cannot start still creates the
            // pane (spending its id) in the dead state with status 1 and the
            // error written to its screen; `remain-on-exit` decides whether it
            // stays dead or closes immediately.
            let cell_pixels = self
                .windows
                .get(&wid)
                .map_or((0, 0), |w| (w.xpixel, w.ypixel));
            let spawn = self.next_spawn;
            self.next_spawn += 1;
            self.next_pane = self.next_pane.max(new + 1);
            let history_limit = self.session_options(session).history_limit;
            let mut emu = self.new_emulator(r.h.max(1), r.w.max(1), history_limit);
            emu.set_cell_pixel_size(cell_pixels.0, cell_pixels.1);
            let mut msg = e.replace('\n', "\r\n");
            msg.push_str("\r\n");
            drop(emu.process(msg.as_bytes()));
            let code = Some(1);
            self.panes.insert(
                new,
                Pane {
                    id: new,
                    window: wid,
                    pty: PaneIo::empty(),
                    emu,
                    rect: r,
                    start_cwd: cwd,
                    copy: None,
                    saved_copy: None,
                    last_search: None,
                    spawn,
                    argv: argv.unwrap_or_default(),
                    dead: Some(code),
                    dead_time: Some(std::time::SystemTime::now()),
                    dead_signal: None,
                    dead_line_at: None,
                    clock: false,
                    view: None,
                    input_off: false,
                    focused: false,
                    output: crate::output::OutputHandle::default(),
                    pipe: None,
                    holder_piping: false,
                    hooks: crate::hooks::HookTable::new(),
                    options: tmxr_config::OwnOptions::default(),
                    scrollbar_shown_until: None,
                },
            );
            let ctx = crate::cmds::Ctx {
                pane: Some(new),
                ..crate::cmds::Ctx::default()
            };
            let scope = crate::hooks::HookScope {
                session: Some(session),
                window: Some(wid),
                pane: Some(new),
            };
            self.queue_hook("pane-created", ctx.clone(), scope);
            let remain = self.pane_options(new).remain_on_exit.keeps(code);
            if remain {
                self.queue_hook("pane-died", ctx, crate::hooks::HookScope::default());
                if let Some(p) = self.panes.get_mut(&new) {
                    p.dead_line_at = Some(Instant::now());
                }
                self.write_dead_line(new);
                if focus {
                    self.select_pane(new);
                }
                self.relayout(wid);
                return Ok((new, false));
            }
            return Ok((new, true));
        }
        let ctx = crate::cmds::Ctx {
            pane: Some(new),
            ..crate::cmds::Ctx::default()
        };
        let scope = crate::hooks::HookScope {
            session: Some(session),
            window: Some(wid),
            pane: Some(new),
        };
        self.queue_hook("pane-created", ctx, scope);
        if focus {
            self.select_pane(new);
        }
        self.relayout(wid);
        Ok((new, false))
    }

    /// Close a dead pane left by [`Server::split_pane`] when `remain-on-exit`
    /// is off, firing `pane-exited` and removing it from its window.
    pub(crate) fn close_failed_split(&mut self, wid: WindowId, pid: PaneId) {
        let ctx = crate::cmds::Ctx {
            pane: Some(pid),
            ..crate::cmds::Ctx::default()
        };
        self.queue_hook("pane-exited", ctx, crate::hooks::HookScope::default());
        self.panes.remove(&pid);
        if let Some(win) = self.windows.get_mut(&wid) {
            let _ = win.layout.remove_leaf(pid as usize);
            win.order.retain(|&p| p != pid);
        }
        self.relayout(wid);
    }

    /// Split `target`'s cell in its window's layout and put `new` in the new
    /// half (the layout half of `split-window`, shared with `join-pane`).
    ///
    /// With `full` (tmux's `-f`, `SPAWN_FULLSIZE`) the whole window splits:
    /// the new pane spans it, sized against its width or height, and goes
    /// first or last in the pane list.
    pub fn insert_leaf(
        &mut self,
        target: PaneId,
        new: PaneId,
        horizontal: bool,
        before: bool,
        full: bool,
        size: Option<SplitSize>,
    ) -> Result<(), String> {
        let wid = self.panes.get(&target).ok_or("no such pane")?.window;
        let win = self.windows.get_mut(&wid).ok_or("no such window")?;
        win.zoomed = false;
        let dir = if horizontal {
            SplitDir::Vertical
        } else {
            SplitDir::Horizontal
        };
        let target_rect = self.panes.get(&target).map(|p| p.rect).unwrap_or_default();
        let len = match (full, horizontal) {
            (true, true) => win.cols,
            (true, false) => win.rows,
            (false, true) => target_rect.w,
            (false, false) => target_rect.h,
        };
        if len < 3 {
            return Err("pane too small".into());
        }
        // Cells for each side as tmux 3.6's layout_split_pane: `second` is
        // the bottom / right pane, the border one cell between them. With no
        // size the new pane gets the smaller half.
        let asked = match size {
            Some(SplitSize::Cells(n)) => Some(n),
            Some(SplitSize::Percent(p)) => {
                Some(u16::try_from(u32::from(len) * u32::from(p.min(100)) / 100).unwrap_or(len))
            }
            None => None,
        };
        let second = match asked {
            None => len.div_ceil(2) - 1,
            Some(n) if before => len.saturating_sub(n).saturating_sub(1),
            Some(n) => n,
        }
        .clamp(1, len - 2);
        let first = len - 1 - second;
        // hjkl-layout gives the first child round(len × ratio) cells, its
        // border among them.
        let ratio = f32::from(first + 1) / f32::from(len);
        let t = target as usize;
        let n = new as usize;
        let pair = move |old: LayoutTree| {
            let (a, b) = if before {
                (LayoutTree::Leaf(n), old)
            } else {
                (old, LayoutTree::Leaf(n))
            };
            LayoutTree::split(dir, ratio, a, b)
        };
        if full {
            let root = std::mem::replace(&mut win.layout, LayoutTree::Leaf(n));
            win.layout = pair(root);
            // tmux's pane list: first with -b, else last.
            if !win.order.is_empty() {
                if before {
                    win.order.insert(0, new);
                } else {
                    win.order.push(new);
                }
            }
        } else {
            win.layout
                .replace_leaf(t, move |id| pair(LayoutTree::Leaf(id)));
            // tmux's pane list: the new pane after its target, before with -b.
            if let Some(i) = win.order.iter().position(|p| *p == target) {
                win.order.insert(if before { i } else { i + 1 }, new);
            }
        }
        Ok(())
    }

    /// Unzoom `wid` for a command that rearranges it, as tmux's
    /// `window_push_zoom`. Returns whether to zoom it again afterwards
    /// ([`Server::pop_zoom`]): with `keep` (`-Z`), when it was zoomed, or
    /// with `always` whether it was or not.
    pub fn push_zoom(&mut self, wid: WindowId, always: bool, keep: bool) -> bool {
        let Some(win) = self.windows.get_mut(&wid) else {
            return false;
        };
        let again = keep && (always || win.zoomed);
        if win.zoomed {
            win.zoomed = false;
            self.relayout(wid);
        }
        again
    }

    /// Zoom `wid`'s active pane again after [`Server::push_zoom`] said to,
    /// as tmux's `window_pop_zoom` (a window of one pane does not zoom).
    pub fn pop_zoom(&mut self, wid: WindowId, again: bool) {
        if let Some(win) = self.windows.get_mut(&wid)
            && again
            && win.panes().len() > 1
        {
            win.zoomed = true;
            self.relayout(wid);
        }
    }

    pub fn select_pane(&mut self, pane: PaneId) {
        let Some(wid) = self.panes.get(&pane).map(|p| p.window) else {
            return;
        };
        if let Some(win) = self.windows.get_mut(&wid)
            && win.active != pane
        {
            win.set_active(pane);
            if win.zoomed {
                win.zoomed = false;
                self.relayout(wid);
            }
        }
        self.mark_window_dirty(wid);
    }

    pub fn kill_pane(&mut self, pane: PaneId) {
        if let Some(mut p) = self.panes.remove(&pane) {
            let _ = p.pty.kill();
            self.commands.remove(&pane);
            self.remove_pane_from_window(p.window, pane);
        }
    }

    pub(crate) fn remove_pane_from_window(&mut self, wid: WindowId, pane: PaneId) {
        // A pane leaving its window loses the mark, as tmux's
        // window_lost_pane clears it.
        if self.marked == Some(pane) {
            self.marked = None;
        }
        let Some(win) = self.windows.get_mut(&wid) else {
            return;
        };
        match win.layout.remove_leaf(pane as usize) {
            Ok(focus) => {
                // The pane gone is no last pane, and the latest of them takes
                // its place, leaving them, as tmux 3.8's window_lost_pane.
                win.forget_last(pane);
                if win.active == pane {
                    win.active = win
                        .last_panes
                        .iter()
                        .copied()
                        .find(|l| win.layout.contains(*l as usize))
                        .unwrap_or(focus as PaneId);
                    let active = win.active;
                    win.forget_last(active);
                }
                win.zoomed = false;
                self.relayout(wid);
            }
            Err(_) => self.kill_window(wid),
        }
    }

    /// A program's `ESC k name ESC \`, as tmux's `input_exit_rename`: a
    /// name renames the window and stops automatic renaming; an empty one
    /// gives automatic-rename back to the inherited value, and empties the
    /// name if that is off.
    fn program_rename(&mut self, wid: WindowId, name: &[u8]) {
        let Ok(name) = std::str::from_utf8(name) else {
            return;
        };
        let Some(win) = self.windows.get_mut(&wid) else {
            return;
        };
        if name.is_empty() {
            win.options.automatic_rename = None;
            if !self.window_options(wid).automatic_rename
                && let Some(win) = self.windows.get_mut(&wid)
            {
                win.name.clear();
            }
        } else {
            win.options.automatic_rename = Some(false);
            name.clone_into(&mut win.name);
        }
        self.mark_window_dirty(wid);
    }

    /// Write the dead lines whose programs' output has gone quiet.
    pub(super) fn write_due_dead_lines(&mut self) {
        let now = Instant::now();
        let due: Vec<PaneId> = self
            .panes
            .values()
            .filter(|p| p.dead_line_at.is_some_and(|t| t <= now))
            .map(|p| p.id)
            .collect();
        for pid in due {
            self.write_dead_line(pid);
        }
    }

    /// The soonest a dead line is due, for the server loop to wake.
    pub(super) fn next_dead_line(&self) -> Option<Instant> {
        self.panes.values().filter_map(|p| p.dead_line_at).min()
    }

    /// Let go of the redraws programs have held for too long without a
    /// `CSI ? 2026 l`, drawing their panes as they are, as tmux's
    /// screen_write_sync_callback.
    pub(super) fn end_due_syncs(&mut self) {
        let now = Instant::now();
        let mut windows = Vec::new();
        for p in self.panes.values_mut() {
            if p.emu.sync_until().is_some_and(|t| t <= now) && p.emu.end_sync() {
                windows.push(p.window);
            }
        }
        for w in windows {
            self.mark_window_output(w);
        }
    }

    /// The soonest a held redraw runs out, for the server loop to wake.
    pub(super) fn next_sync_end(&self) -> Option<Instant> {
        self.panes.values().filter_map(|p| p.emu.sync_until()).min()
    }

    /// Hide overlay scrollbars (`modal` / `auto-hide`) whose timeout has
    /// elapsed, redrawing their windows.
    pub(crate) fn hide_due_scrollbars(&mut self) {
        let now = Instant::now();
        let mut windows = Vec::new();
        for p in self.panes.values_mut() {
            if p.scrollbar_shown_until.is_some_and(|t| t <= now) {
                p.scrollbar_shown_until = None;
                windows.push(p.window);
            }
        }
        for w in windows {
            self.mark_window_dirty(w);
        }
    }

    /// The soonest an overlay scrollbar hides, for the server loop to wake.
    pub(crate) fn next_scrollbar_hide(&self) -> Option<Instant> {
        self.panes
            .values()
            .filter_map(|p| p.scrollbar_shown_until)
            .min()
    }

    /// The answers to pane `pid`'s colour queries, as tmux's input_osc_10,
    /// `_11` and `_12`: the foreground and background its `window-style` (or
    /// `window-active-style`) gives, else those of the terminal of the first
    /// client attached to a session holding its window that said them
    /// (window_get_bg_client), and its cursor's colour (the program's, else
    /// `cursor-colour`), each as `rgb:rrrr/gggg/bbbb` ended as its query
    /// was. A colour nothing gives gets no answer.
    /// Pane `pid`'s `replies` from its emulator, with the answers to its
    /// `queries` (from [`tmxr_term::Emulator::take_queries`]) where they
    /// fall among them, so the program reads them in the order it asked.
    fn answer_queries(&mut self, pid: PaneId, replies: &[u8], queries: &[(usize, Query)]) {
        let mut from = 0;
        for &(at, query) in queries {
            self.reply_to_pane(pid, replies[from..at].to_vec());
            from = at;
            match query {
                Query::Colour { which, bel } => {
                    let answer = self.colour_answer(pid, which, bel);
                    self.reply_to_pane(pid, answer);
                }
                Query::Theme => {
                    let report: &[u8] = match self.pane_theme(pid) {
                        Some(ttyr::event::ColorScheme::Dark) => b"\x1b[?997;1n",
                        Some(ttyr::event::ColorScheme::Light) => b"\x1b[?997;2n",
                        _ => b"",
                    };
                    self.reply_to_pane(pid, report.to_vec());
                }
                Query::Palette { index, bel } => self.ask_palette(pid, index, bel),
            }
        }
        self.reply_to_pane(pid, replies[from..].to_vec());
    }

    /// The answer to pane `pid`'s query for colour `which` (OSC 10, 11 or
    /// 12), ended by a BEL where `bel`; nothing where it has none.
    fn colour_answer(&self, pid: PaneId, which: u8, bel: bool) -> Vec<u8> {
        let colour = match which {
            10 => self.pane_colour(pid, true),
            11 => self.pane_colour(pid, false),
            _ => self
                .panes
                .get(&pid)
                .and_then(|p| p.emu.cursor_colour())
                .or_else(|| tmxr_command::colour::rgb(&self.pane_options(pid).cursor_colour)),
        };
        let Some(c) = colour else {
            return Vec::new();
        };
        let [_, r, g, b] = c.to_be_bytes();
        let end = if bel { "\x07" } else { "\x1b\\" };
        format!("\x1b]{which};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}{end}").into_bytes()
    }

    /// Pane `pid`'s foreground (`fg`) or background as RGB, as tmux's
    /// window_pane_get_fg / _bg: what its styles and program give, else
    /// the colour of the terminal of the first client attached to a session
    /// holding its window that said it (window_get_bg_client).
    fn pane_colour(&self, pid: PaneId, fg: bool) -> Option<u32> {
        let colours = crate::render::pane_default_colours(self, pid);
        let client = self.clients.iter().find_map(|(&id, c)| {
            let window = self.panes.get(&pid)?.window;
            let s = self.sessions.get(&c.att.as_ref()?.session)?;
            s.index_of(window).map(|_| id)
        });
        let theme = crate::render::ThemeColours::resolve(
            self,
            &crate::vars::Vars::for_pane(self, Some(pid), client),
        );
        let resolved = if fg { colours.fg } else { colours.bg }.map(|c| theme.resolve_colour(c));
        let own = match resolved {
            None
            | Some(tmxr_command::format::Colour::Default)
            | Some(tmxr_command::format::Colour::Theme(_)) => None,
            Some(tmxr_command::format::Colour::Indexed(n)) => {
                Some(tmxr_command::colour::indexed(n))
            }
            Some(tmxr_command::format::Colour::Rgb(r, g, b)) => {
                Some(u32::from_be_bytes([0, r, g, b]))
            }
        };
        own.or_else(|| {
            self.clients_on(pid).find_map(|c| {
                let (cfg, cbg) = c.terminal_colours;
                if fg { cfg } else { cbg }
            })
        })
    }

    /// The attached clients whose session holds pane `pid`'s window.
    pub(crate) fn clients_on(&self, pid: PaneId) -> impl Iterator<Item = &super::Client> {
        let window = self.panes.get(&pid).map(|p| p.window);
        self.clients.values().filter(move |c| {
            c.att
                .as_ref()
                .and_then(|a| self.sessions.get(&a.session))
                .zip(window)
                .is_some_and(|(s, w)| s.index_of(w).is_some())
        })
    }

    /// Pane `pid`'s color scheme, as tmux's window_pane_get_theme: its
    /// background's (light where its red, green and blue add up to more
    /// than half their most, as colour_totheme), else the one theme its
    /// clients have, if they agree.
    fn pane_theme(&self, pid: PaneId) -> Option<ttyr::event::ColorScheme> {
        use ttyr::event::ColorScheme;
        if let Some(bg) = self.pane_colour(pid, false) {
            let [_, r, g, b] = bg.to_be_bytes();
            let brightness = u32::from(r) + u32::from(g) + u32::from(b);
            return Some(if brightness > 382 {
                ColorScheme::Light
            } else {
                ColorScheme::Dark
            });
        }
        let mut themes = self.clients_on(pid).filter_map(|c| c.theme);
        let first = themes.next()?;
        themes.all(|t| t == first).then_some(first)
    }

    pub(crate) fn pty_event(&mut self, pid: PaneId, ev: PtyEvent) {
        match ev {
            PtyEvent::Output(bytes) => {
                let options = self.pane_options(pid);
                let (allow_title, alternate_ok, cursor_style) = (
                    options.allow_set_title,
                    options.alternate_screen,
                    options.cursor_style.ps(),
                );
                let extended_keys = self.extended_keys();
                let Some(p) = self.panes.get_mut(&pid) else {
                    return;
                };
                p.emu.set_alternate_screen(alternate_ok);
                p.emu.set_extended_keys(extended_keys);
                p.emu.set_cursor_style_option(cursor_style);
                // Output after the exit puts the dead line off again; once
                // it is written, tmux has closed the pane's terminal
                // (server_destroy_pane), so nothing more is read.
                match p.dead_line_at.as_mut() {
                    Some(at) => *at = Instant::now() + DEAD_LINE_QUIET,
                    None if p.dead.is_some() => return,
                    None => {}
                }
                let alternate = p.emu.screen().alternate_screen();
                let title = p.emu.title().map(str::to_owned);
                let replies = p.emu.process(&bytes);
                let queries = p.emu.take_queries();
                // Output copy mode does not show, as tmux's
                // PANE_UNSEENCHANGES.
                if let Some(cm) = p.copy.as_mut() {
                    cm.unseen_changes = true;
                }
                if let Some(cm) = p.saved_copy.as_mut() {
                    cm.unseen_changes = true;
                }
                // A new title redraws the status line, as tmux's.
                let retitled = allow_title && p.emu.title() != title.as_deref();
                // allow-set-title off: the program's OSC 0 / 2 is ignored.
                if !allow_title && p.emu.title() != title.as_deref() {
                    match title {
                        Some(t) => p.emu.set_title(t),
                        None => p.emu.clear_title(),
                    }
                }
                // A scrollbar hides on the alternate screen, as tmux's.
                if p.emu.screen().alternate_screen() != alternate {
                    self.refit_scrollbar(pid);
                }
                self.copy_line_output(pid);
                self.answer_queries(pid, &replies, &queries);
                let Some(p) = self.panes.get_mut(&pid) else {
                    return;
                };
                if let Some(pipe) = &p.pipe {
                    pipe.send(&bytes);
                }
                let bell = p.emu.take_bell();
                let clips = p.emu.take_clipboard();
                let passthrough = p.emu.take_passthrough();
                let rename = p.emu.take_rename();
                let shell_marks = p.emu.take_shell_marks();
                let wid = p.window;
                if let Some(name) = rename
                    && self.pane_options(pid).allow_rename
                {
                    self.program_rename(wid, &name);
                }
                let pane_scope = crate::hooks::HookScope {
                    window: Some(wid),
                    pane: Some(pid),
                    ..crate::hooks::HookScope::default()
                };
                let pane_ctx = crate::cmds::Ctx {
                    pane: Some(pid),
                    ..crate::cmds::Ctx::default()
                };
                if bell {
                    self.queue_hook("pane-bell", pane_ctx.clone(), pane_scope);
                    if self.window_options(wid).monitor_bell {
                        crate::alerts::raise(self, wid, crate::alerts::Alert::Bell);
                    }
                }
                if let Some(w) = self.windows.get_mut(&wid) {
                    w.last_output = std::time::Instant::now();
                    w.silence.clear();
                    w.silence_raised = false;
                }
                if !bytes.is_empty() {
                    self.queue_hook("pane-activity", pane_ctx.clone(), pane_scope);
                }
                if self.window_options(wid).monitor_activity {
                    crate::alerts::raise(self, wid, crate::alerts::Alert::Activity);
                }
                for mark in shell_marks {
                    let hook = match mark {
                        tmxr_term::ShellMark::Prompt => "pane-shell-prompt",
                        tmxr_term::ShellMark::CommandStarted => "pane-command-started",
                        tmxr_term::ShellMark::CommandFinished => "pane-command-finished",
                    };
                    self.queue_hook(hook, pane_ctx.clone(), pane_scope);
                }
                for (_, data) in clips {
                    self.program_clipboard(pid, &data);
                }
                // tmux drops passthrough unless it is allowed (and supported by
                // the pane's terminal backend, e.g. the holder's bundled ConPTY).
                if self.pane_options(pid).allow_passthrough
                    && self.panes.get(&pid).is_some_and(|p| p.pty.bundled_conpty())
                {
                    for (data, cursor) in passthrough {
                        self.forward_passthrough(pid, &data, cursor);
                    }
                }
                if retitled {
                    self.mark_window_dirty(wid);
                } else {
                    self.mark_window_output(wid);
                }
            }
            PtyEvent::Exited { code, signal } => {
                debug!(pane = pid, ?code, ?signal, "pane exited");
                let ctx = crate::cmds::Ctx {
                    pane: Some(pid),
                    ..crate::cmds::Ctx::default()
                };
                // A pane kept dead fires pane-died, one that goes
                // pane-exited, as tmux's.
                let remain = self.pane_options(pid).remain_on_exit.keeps(code);
                let hook = if remain { "pane-died" } else { "pane-exited" };
                self.queue_hook(hook, ctx, crate::hooks::HookScope::default());
                if remain && let Some(p) = self.panes.get_mut(&pid) {
                    p.dead = Some(code);
                    p.dead_time = Some(std::time::SystemTime::now());
                    p.dead_signal = signal;
                    // The line waits for output still on its way, as tmux's
                    // window_pane_destroy_ready waits for unread bytes.
                    p.dead_line_at = Some(Instant::now() + DEAD_LINE_QUIET);
                    let window = p.window;
                    self.commands.remove(&pid);
                    self.mark_window_dirty(window);
                } else if let Some(mut p) = self.panes.remove(&pid) {
                    let _ = p.pty.kill();
                    self.commands.remove(&pid);
                    let wid = self
                        .windows
                        .values()
                        .find(|w| w.layout.contains(pid as usize))
                        .map(|w| w.id);
                    if let Some(w) = wid {
                        self.remove_pane_from_window(w, pid);
                    }
                }
            }
            // Every output event came before it: the line can go now.
            PtyEvent::Eof => {
                if self
                    .panes
                    .get(&pid)
                    .is_some_and(|p| p.dead_line_at.is_some())
                {
                    self.write_dead_line(pid);
                }
            }
        }
    }

    /// Feed replayed output bytes (`seq < live_from`) from a pane holder into
    /// `pid`'s emulator without triggering any side effects: no query replies,
    /// no clipboard writes, no passthrough, no window renames, no bells, no
    /// `pipe-pane` writes, and no hooks or alerts.
    pub(crate) fn replay_pane_output(&mut self, pid: PaneId, bytes: &[u8]) {
        let options = self.pane_options(pid);
        let (allow_title, alternate_ok, cursor_style) = (
            options.allow_set_title,
            options.alternate_screen,
            options.cursor_style.ps(),
        );
        let extended_keys = self.extended_keys();
        let Some(p) = self.panes.get_mut(&pid) else {
            return;
        };
        p.emu.set_alternate_screen(alternate_ok);
        p.emu.set_extended_keys(extended_keys);
        p.emu.set_cursor_style_option(cursor_style);
        let alternate = p.emu.screen().alternate_screen();
        let title = p.emu.title().map(str::to_owned);
        // Process into the screen and discard all replies and side effects.
        drop(p.emu.process(bytes));
        drop(p.emu.take_queries());
        let _ = p.emu.take_bell();
        drop(p.emu.take_clipboard());
        drop(p.emu.take_passthrough());
        drop(p.emu.take_rename());
        drop(p.emu.take_shell_marks());
        let retitled = allow_title && p.emu.title() != title.as_deref();
        if !allow_title && p.emu.title() != title.as_deref() {
            match title {
                Some(t) => p.emu.set_title(t),
                None => p.emu.clear_title(),
            }
        }
        let wid = p.window;
        if p.emu.screen().alternate_screen() != alternate {
            self.refit_scrollbar(pid);
        }
        if retitled {
            self.mark_window_dirty(wid);
        } else {
            self.mark_window_output(wid);
        }
    }
}

fn spawn_request_from_spec(
    spec: SpawnSpec,
    spawn_id: u64,
    pane_id: PaneId,
) -> tmxr_proto::holder::SpawnRequest {
    tmxr_proto::holder::SpawnRequest {
        argv: spec.argv,
        cwd: spec.cwd,
        env: spec.env,
        unset_env: spec.env_remove,
        cols: spec.cols,
        rows: spec.rows,
        pixel_width: spec.pixel_width,
        pixel_height: spec.pixel_height,
        login_shell: spec.login_shell,
        spawn_id,
        pane_id,
    }
}
