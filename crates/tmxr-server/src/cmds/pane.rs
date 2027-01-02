//! Pane commands, including the vim/hjkl navigator.

use std::fmt::Write as _;

use ratatui::style::{
    Color,
    Modifier,
    Style,
};
use tmxr_command::{
    Args,
    Key,
    Parsed,
};

use super::{
    Ctx,
    Outcome,
    Res,
    attached_client,
    cwd_arg,
    dir_flag,
    list_item,
};
use crate::model::{
    PaneId,
    SessionId,
    WindowId,
};
use crate::overlay::Overlay;
use crate::server::{
    Server,
    SplitSize,
};
use crate::target;
use crate::vars::Vars;

/// How deep `send-keys -K` may go in keys sent by its own keys' binds,
/// as `source-file`'s nesting is bounded.
const SENT_KEY_DEPTH_LIMIT: usize = 50;

pub(super) fn run(
    srv: &mut Server,
    ctx: &Ctx,
    p: &Parsed,
    out: &mut Outcome,
) -> Result<bool, String> {
    let a = &p.args;
    let pos = a.positional();
    match p.name() {
        "split-window" => {
            let (sid, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
            let size = split_size(a)?;
            let cwd = cwd_arg(srv, ctx, Some(pid), a)
                .or_else(|| srv.panes.get(&pid).map(|p| p.start_cwd.clone()))
                .unwrap_or_else(crate::util::home_dir);
            // -I with no command, or an empty command: an empty pane, as
            // tmux's SPAWN_EMPTY; -I shows the client's input in it.
            let input = a.has('I') && pos.is_empty();
            let empty = input || matches!(pos, [only] if only.is_empty());
            // Taken before anything changes, so refused input makes no pane.
            let stdin = if input {
                super::take_stdin(srv, ctx)?
            } else {
                None
            };
            // -Z: the window zoomed on the active pane after, zoomed before
            // or not, as tmux's.
            let zoom = srv.push_zoom(wid, true, a.has('Z'));
            let (new, close) = srv.split_pane(
                pid,
                a.has('h'),
                a.has('b'),
                a.has('f'),
                size,
                cwd,
                (!empty).then(|| pos.to_vec()),
                &super::env_flags(a)?,
                !a.has('d'),
            )?;
            if !close {
                srv.pop_zoom(wid, zoom);
                if let Some(bytes) = stdin {
                    srv.feed_empty_pane(new, &bytes)?;
                }
            }
            super::print_new(srv, ctx, a, out, sid, Some(new), super::NEW_PANE_TEMPLATE);
            if close {
                srv.close_failed_split(wid, new);
                srv.pop_zoom(wid, zoom);
            }
        }
        "kill-pane" => {
            let (_, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
            if a.has('a') {
                let others: Vec<PaneId> = srv.windows[&wid]
                    .panes()
                    .into_iter()
                    .filter(|p| *p != pid)
                    .collect();
                for p in others {
                    srv.kill_pane(p);
                }
            } else {
                srv.kill_pane(pid);
            }
        }
        "select-pane" if a.has('m') || a.has('M') => {
            // -m toggles the mark on the pane, -M clears it.
            let pid = target::pane(srv, ctx, a.value('t'))?.2;
            let old = srv.marked_pane();
            srv.marked = (a.has('m') && old != Some(pid)).then_some(pid);
            for p in [old, srv.marked].into_iter().flatten() {
                let w = srv.panes[&p].window;
                srv.mark_window_dirty(w);
            }
        }
        "select-pane" if a.has('d') || a.has('e') => {
            let (_, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            // -e wins, as tmux's.
            set_input_off(srv, pid, !a.has('e'));
        }
        "select-pane" => {
            let (_, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
            // -T titles the pane (the program may title it again).
            if let Some(title) = a.value('T') {
                let title = super::expand_for(srv, ctx, Some(pid), title);
                let p = srv.panes.get_mut(&pid).ok_or("no such pane")?;
                p.emu.set_title(title);
                srv.mark_window_dirty(wid);
                return Ok(true);
            }
            let to = if a.has('l') {
                srv.windows[&wid].last_pane().ok_or("no last pane")?
            } else if let Some(d) = dir_flag(a) {
                let w = &srv.windows[&wid];
                let rects = crate::layout::pane_rects(&w.layout, w.cols, w.rows);
                match crate::layout::neighbour(&rects, pid, w.last_pane(), d, w.cols, w.rows) {
                    Some(n) => n,
                    None => return Ok(true),
                }
            } else {
                pid
            };
            // -Z: a zoomed window stays zoomed, now on the selected pane.
            let zoom = srv.push_zoom(wid, false, a.has('Z'));
            srv.select_pane(to);
            srv.pop_zoom(wid, zoom);
        }
        "last-pane" => {
            let (_, wid, _) = target::window(srv, ctx, a.value('t'))?;
            // With none, a window of two panes takes the other one, as
            // tmux's.
            let win = &srv.windows[&wid];
            let other = || {
                let panes = win.panes();
                (panes.len() == 2).then(|| panes.into_iter().find(|p| *p != win.active))?
            };
            let last = win.last_pane().or_else(other).ok_or("no last pane")?;
            // -d / -e: the last pane's input off or on, and it stays last.
            if a.has('d') || a.has('e') {
                set_input_off(srv, last, a.has('d'));
            } else {
                let zoom = srv.push_zoom(wid, false, a.has('Z'));
                srv.select_pane(last);
                srv.pop_zoom(wid, zoom);
            }
        }
        "navigate-pane" => navigate(srv, ctx, a)?,
        "resize-pane" => {
            if a.has('M') {
                return crate::mouse::resize_drag(srv, ctx).map(|()| true);
            }
            let (_, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
            if a.has('Z') {
                let w = srv.windows.get_mut(&wid).ok_or("no window")?;
                if w.panes().len() > 1 || w.zoomed {
                    // Zooming another pane makes it active, the one before
                    // it the last, as tmux's window_zoom.
                    w.set_active(pid);
                    w.zoomed = !w.zoomed;
                }
                srv.relayout(wid);
                return Ok(true);
            }
            // -x / -y: an absolute width or height, cells or a percentage
            // of the window's, as tmux's.
            for (flag, horizontal) in [('x', true), ('y', false)] {
                let Some(v) = a.value(flag) else { continue };
                let w = srv.windows.get_mut(&wid).ok_or("no window")?;
                let whole = if horizontal { w.cols } else { w.rows };
                let what = if horizontal { "width" } else { "height" };
                let size = crate::layout::size_spec(v, u16::MAX, whole)
                    .ok_or_else(|| format!("{what} {v}"))?;
                w.zoomed = false;
                let (cols, rows) = (w.cols, w.rows);
                crate::layout::resize_to(&mut w.layout, pid, horizontal, size, cols, rows);
                srv.relayout(wid);
            }
            let cells: u16 = pos
                .first()
                .map_or(Ok(1), |n| n.parse())
                .map_err(|_| "bad adjustment")?;
            if let Some(d) = dir_flag(a) {
                let w = srv.windows.get_mut(&wid).ok_or("no window")?;
                w.zoomed = false;
                let (cols, rows) = (w.cols, w.rows);
                crate::layout::resize(&mut w.layout, pid, d, cells, cols, rows);
                srv.relayout(wid);
            }
        }
        "swap-pane" => {
            let (_, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
            let marked = srv.marked_pane().filter(|_| !a.has('U') && !a.has('D'));
            let (src, dst) = match (a.value('s'), marked) {
                (Some(s), _) => (target::pane(srv, ctx, Some(s))?.2, pid),
                (None, Some(m)) => (m, pid),
                (None, None) => {
                    // -U / -D: the previous / next pane is the source, as
                    // tmux's.
                    let panes = srv.windows.get(&wid).ok_or("no window")?.panes();
                    let i = panes.iter().position(|p| *p == pid).unwrap_or(0);
                    let n = panes.len();
                    let other = if a.has('U') {
                        panes[(i + n - 1) % n]
                    } else {
                        panes[(i + 1) % n]
                    };
                    (other, pid)
                }
            };
            // -Z: each window zoomed before stays zoomed, as tmux's.
            let (src_w, dst_w) = (srv.panes[&src].window, srv.panes[&dst].window);
            let zoom_dst = srv.push_zoom(dst_w, false, a.has('Z'));
            let zoom_src = src_w != dst_w && srv.push_zoom(src_w, false, a.has('Z'));
            let swapped = srv.swap_panes(src, dst, a.has('d'));
            srv.pop_zoom(src_w, zoom_src);
            srv.pop_zoom(dst_w, zoom_dst);
            swapped?;
        }
        "respawn-pane" => {
            let (_, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            // A running program is only replaced with -k; a dead pane (kept
            // by remain-on-exit) is respawned as is.
            if !a.has('k') && srv.panes[&pid].dead.is_none() {
                return Err(format!("respawn pane failed: pane %{pid} still active"));
            }
            let cwd = cwd_arg(srv, ctx, Some(pid), a);
            srv.respawn_pane(pid, pos.to_vec(), cwd, &super::env_flags(a)?)?;
        }
        "respawn-window" => {
            // tmux: the window goes back to one pane, its first, respawned.
            let (_, _, wid) = target::window(srv, ctx, a.value('t'))?;
            let panes = srv.windows.get(&wid).ok_or("no window")?.panes();
            let first = *panes.first().ok_or("window has no panes")?;
            if !a.has('k') && panes.iter().any(|p| srv.panes[p].dead.is_none()) {
                return Err(format!("respawn window failed: window @{wid} still active"));
            }
            for p in &panes[1..] {
                srv.kill_pane(*p);
            }
            let cwd = cwd_arg(srv, ctx, Some(first), a);
            srv.respawn_pane(first, pos.to_vec(), cwd, &super::env_flags(a)?)?;
        }
        "copy-command-line" => {
            let (_, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            srv.copy_command_line(pid)?;
        }
        "pipe-pane" => {
            let (sid, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            let line = pos
                .first()
                .filter(|l| !l.is_empty())
                .map(|l| super::expand_for(srv, ctx, Some(pid), l));
            // Neither -I nor -O: the pane's output, as tmux's default.
            let dir = crate::pipe::Direction {
                output: a.has('O') || !a.has('I'),
                input: a.has('I'),
            };
            let shell = srv.session_options(sid).default_shell.clone();
            let env = srv.child_env(Some(sid));
            let events = srv.events.clone();
            let is_holder = srv.panes.get(&pid).ok_or("no such pane")?.pty.is_holder();
            if is_holder {
                let p = srv.panes.get_mut(&pid).ok_or("no such pane")?;
                // An open pipe always closes first; -o makes the command a toggle.
                let had = p.holder_piping;
                if had {
                    p.holder_piping = false;
                    let _ = p.pty.stop_pipe();
                }
                if let Some(line) = line.filter(|_| !(a.has('o') && had)) {
                    let argv = crate::util::shell_command(&line, shell.as_deref());
                    let req = tmxr_proto::holder::PipeRequest {
                        argv,
                        cwd: None,
                        env: env.set,
                        out: dir.output,
                        input: dir.input,
                    };
                    p.pty
                        .start_pipe(req)
                        .map_err(|e| format!("pipe-pane: {line}: {e}"))?;
                    p.holder_piping = true;
                }
            } else {
                // An open pipe always closes first; -o makes the command a toggle.
                let had = srv
                    .panes
                    .get_mut(&pid)
                    .ok_or("no such pane")?
                    .pipe
                    .take()
                    .is_some();
                if let Some(line) = line.filter(|_| !(a.has('o') && had)) {
                    let id = srv.next_pipe;
                    srv.next_pipe += 1;
                    let pipe = crate::pipe::PanePipe::open(
                        id,
                        (&line, shell.as_deref(), &env),
                        dir,
                        pid,
                        events,
                    )
                    .map_err(|e| format!("pipe-pane: {line}: {e}"))?;
                    if let Some(p) = srv.panes.get_mut(&pid) {
                        p.pipe = Some(pipe);
                    }
                }
            }
        }
        "clear-history" => {
            let (_, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            let p = srv.panes.get_mut(&pid).ok_or("no such pane")?;
            p.emu.clear_history();
            let window = p.window;
            // -H: the pane's hyperlinks go too, those on the screen
            // included, as tmux's screen_reset_hyperlinks.
            if a.has('H') {
                p.emu.screen_mut().clear_hyperlinks();
                crate::copy::forget_links(srv, pid);
            }
            srv.mark_window_dirty(window);
        }
        // tmux's move-pane is join-pane under another name.
        "join-pane" | "move-pane" => {
            let src = match (a.value('s'), srv.marked_pane()) {
                (Some(s), _) => target::pane(srv, ctx, Some(s))?.2,
                (None, Some(m)) => m,
                // The marked pane, else the current one, as tmux's.
                (None, None) => target::pane(srv, ctx, None)?.2,
            };
            let (sid, wid, dst) = target::pane(srv, ctx, a.value('t'))?;
            let size = split_size(a)?;
            srv.join_pane(
                src,
                dst,
                a.has('h'),
                a.has('b'),
                a.has('f'),
                size,
                !a.has('d'),
            )?;
            // Without -d the target's window becomes current too, as tmux's.
            if !a.has('d')
                && let Some(idx) = srv.sessions.get(&sid).and_then(|s| s.index_of(wid))
            {
                srv.select_window(sid, idx)?;
            }
        }
        "rotate-window" => {
            let (_, wid, _) = target::window(srv, ctx, a.value('t'))?;
            // It unzooms, or with -Z zooms again after, as tmux's.
            let zoom = srv.push_zoom(wid, false, a.has('Z'));
            let w = srv.windows.get_mut(&wid).ok_or("no window")?;
            // tmux rotates up unless -D: its pane list turns, each place in
            // it keeping its cell.
            let panes = w.panes();
            w.layout = crate::layout::rotate(&w.layout, &panes, !a.has('D'));
            let mut order = panes;
            if a.has('D') {
                order.rotate_right(1);
            } else {
                order.rotate_left(1);
            }
            // The pane after the active one in the turned list takes over
            // (before it with -D), as tmux's.
            let n = order.len();
            let i = order.iter().position(|p| *p == w.active).unwrap_or(0);
            let next = if a.has('D') {
                order[(i + n - 1) % n]
            } else {
                order[(i + 1) % n]
            };
            if !w.order.is_empty() {
                w.order.clone_from(&order);
            }
            srv.relayout(wid);
            srv.select_pane(next);
            srv.pop_zoom(wid, zoom);
            if n > 1 {
                for pid in order {
                    srv.queue_hook(
                        "pane-moved",
                        Ctx {
                            pane: Some(pid),
                            ..Ctx::default()
                        },
                        crate::hooks::HookScope {
                            window: Some(wid),
                            pane: Some(pid),
                            ..crate::hooks::HookScope::default()
                        },
                    );
                }
            }
        }
        "break-pane" => {
            // As tmux's: -s the pane, -t the window it becomes.
            let (src, wid, pid) = target::pane(srv, ctx, a.value('s'))?;
            let (dst, mut index) = match a.value('t') {
                Some(t) if !t.is_empty() => target::destination(srv, ctx, t)?,
                _ => (src, None),
            };
            // -a / -b: next to the target window, the later ones moving up.
            if a.has('a') || a.has('b') {
                index = srv.index_beside(dst, index, a.has('b'));
            }
            let name = a.value('n');
            // A window's only pane: the window itself moves.
            if srv.windows[&wid].panes().len() < 2 {
                srv.move_window(wid, src, dst, index, !a.has('d'))?;
                if let Some(n) = name
                    && let Some(w) = srv.windows.get_mut(&wid)
                {
                    n.clone_into(&mut w.name);
                    w.options.automatic_rename = Some(false);
                }
                srv.mark_window_dirty(wid);
                srv.queue_hook(
                    "pane-moved",
                    Ctx {
                        pane: Some(pid),
                        ..Ctx::default()
                    },
                    crate::hooks::HookScope {
                        session: Some(dst),
                        window: Some(wid),
                        pane: Some(pid),
                    },
                );
                super::print_new(srv, ctx, a, out, dst, Some(pid), super::NEW_PANE_TEMPLATE);
                return Ok(true);
            }
            if let Some(i) = index
                && srv.sessions[&dst].windows.contains_key(&i)
            {
                return Err(format!("index in use: {i}"));
            }
            let (cols, rows) = (srv.windows[&wid].cols, srv.windows[&wid].rows);
            // The window it leaves takes its last pane as active, and has
            // none after, as tmux's window_lost_pane.
            srv.remove_pane_from_window(wid, pid);
            let title = name.map_or_else(
                || srv.commands.get(&pid).cloned().unwrap_or_default(),
                str::to_owned,
            );
            let new = srv.adopt_pane(dst, pid, title, index, cols, rows, !a.has('d'))?;
            super::claim_window(srv, ctx, new);
            // -n names it for good, as rename-window does.
            if name.is_some()
                && let Some(w) = srv.windows.get_mut(&new)
            {
                w.options.automatic_rename = Some(false);
            }
            srv.relayout(new);
            srv.queue_hook(
                "pane-moved",
                Ctx {
                    pane: Some(pid),
                    ..Ctx::default()
                },
                crate::hooks::HookScope {
                    session: Some(dst),
                    window: Some(new),
                    pane: Some(pid),
                },
            );
            super::print_new(srv, ctx, a, out, dst, Some(pid), super::NEW_PANE_TEMPLATE);
        }
        "list-panes" => {
            // -a every pane on the server, -s every pane in the session,
            // else the target window's; each line says as much as it needs
            // to name its pane, as tmux's.
            let windows: Vec<(SessionId, u32, WindowId)> = if a.has('a') || a.has('s') {
                let only = if a.has('a') {
                    None
                } else {
                    Some(target::session(srv, ctx, a.value('t'))?)
                };
                srv.sessions_by_name()
                    .iter()
                    .filter_map(|s| srv.sessions.get(s))
                    .filter(|s| only.is_none_or(|o| o == s.id))
                    .flat_map(|s| s.windows.iter().map(|(i, w)| (s.id, *i, *w)))
                    .collect()
            } else {
                vec![target::window(srv, ctx, a.value('t'))?]
            };
            for (sid, idx, wid) in windows {
                let w = &srv.windows[&wid];
                for (i, p) in w.panes().iter().enumerate() {
                    let pane = &srv.panes[p];
                    let vars = Vars {
                        srv,
                        session: Some(sid),
                        window: Some(wid),
                        pane: Some(*p),
                        client: None,
                        kind: crate::vars::Kind::Pane,
                    };
                    let line = list_item(a, &vars, || {
                        let prefix = if a.has('a') {
                            format!("{}:{idx}.", srv.sessions[&sid].name)
                        } else if a.has('s') {
                            format!("{idx}.")
                        } else {
                            String::new()
                        };
                        format!(
                            "{prefix}{}: [{}x{}] %{}{}",
                            i as u32 + u32::from(srv.window_options(wid).pane_base_index),
                            pane.rect.w,
                            pane.rect.h,
                            p,
                            if *p == w.active { " (active)" } else { "" }
                        )
                    });
                    if let Some(line) = line {
                        let _ = writeln!(out.stdout, "{line}");
                    }
                }
            }
        }
        "display-panes" => {
            let (_, _, wid) = target::window(srv, ctx, None)?;
            let base = u32::from(srv.window_options(wid).pane_base_index);
            let labels: Vec<(u32, PaneId)> = srv.windows[&wid]
                .panes()
                .into_iter()
                .enumerate()
                .map(|(i, p)| (i as u32 + base, p))
                .collect();
            match attached_client(srv, ctx) {
                // On a client: numbers over the panes; a number selects.
                // -d the time (0: until a key), -N keys go on as usual,
                // the template what a chosen pane runs. tmxr never waits on
                // an overlay, which is tmux's -b.
                Some(c) => {
                    let ms = match a.value('d') {
                        Some(d) => d
                            .parse::<u64>()
                            .map_err(|_| format!("delay {d} is invalid"))?,
                        None => srv.client_session_options(c).display_panes_time,
                    };
                    let time = std::time::Duration::from_millis(ms);
                    let template = pos
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "select-pane -t \"%%%\"".to_owned());
                    let overlay = Overlay::display_panes(labels, time, template, !a.has('N'));
                    if let Some(at) = srv.clients.get_mut(&c).and_then(|c| c.att.as_mut()) {
                        at.overlay = Some(overlay);
                        at.dirty = true;
                    }
                }
                // For a script: the same mapping as text.
                None => {
                    let list: Vec<String> =
                        labels.iter().map(|(i, p)| format!("{i}=%{p}")).collect();
                    let _ = writeln!(out.stdout, "panes: {}", list.join(" "));
                }
            }
        }
        "clock-mode" => {
            let (_, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
            if let Some(p) = srv.panes.get_mut(&pid) {
                p.clock = true;
            }
            srv.mark_window_dirty(wid);
        }
        "capture-pane" => {
            let (_, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            // -S / -E may be formats (`-S -#{history_size}`), as tmux's.
            let start = a
                .value('S')
                .map(|v| super::expand_for(srv, ctx, Some(pid), v));
            let end = a
                .value('E')
                .map(|v| super::expand_for(srv, ctx, Some(pid), v));
            let pane = srv.panes.get_mut(&pid).ok_or("no such pane")?;
            // -a: the normal screen the alternate screen hides, as tmux's
            // saved grid; an error without one, or with -q nothing.
            let normal = a.has('a');
            if normal && !pane.emu.screen().alternate_screen() {
                if !a.has('q') {
                    return Err("no alternate screen".into());
                }
                if a.has('p') {
                    out.stdout.push('\n');
                }
                return Ok(true);
            }
            let range = (start.as_deref(), end.as_deref());
            let flags = CaptureFlags {
                join: a.has('J'),
                keep_spaces: a.has('N'),
                written_only: a.has('T'),
                escapes: a.has('e'),
                normal,
            };
            let mut text = capture(pane.emu.screen_mut(), range, flags);
            // -C: escaped as tmux's GRID_STRING_ESCAPE_SEQUENCES does
            // plain text, its backslashes doubled, and -e's escapes written
            // as `\033`.
            if a.has('C') {
                text = text.replace('\\', "\\\\").replace('\x1b', "\\033");
            }
            if a.has('p') {
                out.stdout.push_str(&text);
            } else {
                srv.add_buffer(text, a.value('b').map(str::to_owned));
            }
        }
        "send-keys" => {
            if a.has('M') {
                return crate::mouse::forward(srv, ctx).map(|()| true);
            }
            // -K: each key to a client (-c, else the best one) as if typed
            // there, its binds and all, as tmux's.
            if a.has('K') {
                let client = super::target_client(srv, ctx, a)?;
                let keys = pos
                    .iter()
                    .map(|k| {
                        k.parse::<tmxr_command::Key>()
                            .map_err(|_| format!("unknown key: {k}"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let repeat = match a.value('N') {
                    Some(n) => n.parse::<usize>().map_err(|_| format!("bad count: {n}"))?,
                    None => 1,
                };
                // A bind that sends its own key stops here rather than when
                // the stack runs out (tmux's never stops).
                if srv.sent_key_depth >= SENT_KEY_DEPTH_LIMIT {
                    return Err("too many nested keys".into());
                }
                srv.sent_key_depth += 1;
                for _ in 0..repeat {
                    for key in &keys {
                        srv.client_key(client, key.to_event(), true);
                    }
                }
                srv.sent_key_depth -= 1;
                srv.update_latest(client);
                return Ok(true);
            }
            let (_, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            // -F: each argument is a format, expanded for the target pane.
            let expanded: Vec<String>;
            let pos = if a.has('F') {
                expanded = pos
                    .iter()
                    .map(|w| super::expand_for(srv, ctx, Some(pid), w))
                    .collect();
                &expanded[..]
            } else {
                pos
            };
            if a.has('X') {
                let (name, rest) = pos.split_first().ok_or("send-keys -X needs a command")?;
                if crate::copy::refuses_args(name, rest) {
                    return Ok(true);
                }
                // A copy command's own arguments may start with `--`, as
                // tmux's default `#` / `*` binds do; it marks their end.
                let rest = rest.strip_prefix(&["--".to_owned()][..]).unwrap_or(rest);
                // -N: repeat count, as typed digits would give.
                if let Some(n) = a.value('N') {
                    let n: usize = n.parse().map_err(|_| format!("bad count: {n}"))?;
                    if let Some(cm) = srv.panes.get_mut(&pid).and_then(|p| p.copy.as_mut()) {
                        cm.count = n.min(crate::copy::MAX_COUNT);
                    }
                }
                if crate::mouse::copy_command_at_mouse(srv, ctx, pid, name) {
                    return Ok(true);
                }
                return crate::copy::command(srv, ctx, pid, name, rest).map(|()| true);
            }
            // -R: the pane's terminal reset first, as tmux's input_reset;
            // with no keys, that is all.
            if a.has('R') {
                if let Some(p) = srv.panes.get_mut(&pid) {
                    p.emu.reset();
                    let window = p.window;
                    srv.mark_window_dirty(window);
                }
                if pos.is_empty() {
                    return Ok(true);
                }
            }
            // -N: the keys again and again, as tmux's.
            let repeat = match a.value('N') {
                Some(n) => n
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("repeat count {n}"))?,
                None => 1,
            };
            // A pane showing the clock takes the first key, as tmux's
            // window_pane_key gives each key to the mode: one sent for an
            // attached client ends the clock, and the keys after reach the
            // program; with none, every key is dropped.
            let from_client = ctx
                .client
                .and_then(|c| srv.clients.get(&c))
                .is_some_and(|c| c.att.is_some());
            for _ in 0..repeat {
                for word in pos {
                    // -H: each word is a byte in hex; one that is not is
                    // skipped, as tmux's.
                    if a.has('H') {
                        if let Ok(b) = u8::from_str_radix(word, 16)
                            && !srv.clock_takes_key(pid, from_client)
                        {
                            srv.type_bytes_to_pane(pid, &[b]);
                        }
                        continue;
                    }
                    // A word is a key only by a name tmux itself knows; a
                    // kitty, hjkl or tmxr-only name is typed, as tmux's.
                    match Key::from_tmux_name(word) {
                        Some(k) if !a.has('l') && word.chars().count() > 1 => {
                            if !srv.clock_takes_key(pid, from_client) {
                                srv.send_key_to_pane(pid, &k.to_event());
                            }
                        }
                        _ => {
                            // Typed text is a key a character.
                            let mut rest = word.chars();
                            while srv.panes.get(&pid).is_some_and(|p| p.clock)
                                && rest.next().is_some()
                            {
                                srv.clock_takes_key(pid, from_client);
                            }
                            srv.type_to_pane(pid, rest.as_str());
                        }
                    }
                }
            }
        }
        "send-prefix" => {
            let (sid, _, pid) = target::pane(srv, ctx, a.value('t'))?;
            let k = srv.prefix_key(sid);
            srv.send_key_to_pane(pid, &k.to_event());
        }

        _ => return Ok(false),
    }
    Ok(true)
}

/// `-l size` of `split-window` / `join-pane`: cells, or `N%` of the pane.
/// A pane's visible rows as `capture-pane` gives them, as tmux's: one line
/// per row, blank rows kept, with its trailing spaces dropped; with `join`
/// (`-J`) a wrapped row runs on into the next and trailing spaces stay.
/// The pane's lines from `start` to `end` (`-S` / `-E`), as tmux's
/// `cmd_capture_pane_history`: 0 is the screen's first row, a negative line
/// is in the history, `-` is the history's top or the screen's bottom, and
/// the default (or a value that is not a number) is the screen. Trailing
/// blanks go unless `keep_blanks` (`-N`); `join` (`-J`) runs a wrapped line
/// into the next. (tmux's `-J` keeps spaces a program wrote at a line's end,
/// which the history snapshot cannot tell from blank cells.)
/// The capture-pane flags that shape each line.
#[derive(Debug, Clone, Copy)]
struct CaptureFlags {
    /// -J: wrapped lines joined, each line's written cells kept whole.
    join: bool,
    /// -N: trailing spaces kept.
    keep_spaces: bool,
    /// -T: only the cells written, not the line's whole allocation.
    written_only: bool,
    /// -e: each change of colour or attribute as tmux's escape for it.
    escapes: bool,
    /// -a: the normal screen under the alternate one, which has no history.
    normal: bool,
}

/// How many cells tmux's grid_expand_line has given a line once `used` of
/// them were written: a quarter of the width, half, or all of it.
fn allocated(used: usize, width: usize) -> usize {
    match used {
        0 => 0,
        n if n < width / 4 => width / 4,
        n if n < width / 2 => width / 2,
        n => n.max(width),
    }
}

/// The lines `start..=end` of a pane as text, as tmux's
/// cmd_capture_pane_history: each line's cells up to its allocation (or,
/// with -T or -J, to what was written), its trailing spaces cut unless -N
/// or -J.
fn capture(
    screen: &mut vt1k::Screen,
    (start, end): (Option<&str>, Option<&str>),
    flags: CaptureFlags,
) -> String {
    let rows = usize::from(tmxr_term::screen_size(screen).0);
    let history = if flags.normal {
        0
    } else {
        screen.scrollback_len()
    };
    let last = (history + rows).saturating_sub(1);
    let line = |value: Option<&str>, dash: usize, default: usize| match value {
        Some("-") => dash,
        Some(v) => v.parse::<i64>().map_or(default, |n| {
            let at = i64::try_from(history).unwrap_or(i64::MAX).saturating_add(n);
            usize::try_from(at).unwrap_or(0).min(last)
        }),
        None => default,
    };
    let top = line(start, 0, history);
    let bottom = line(end, last, last);
    let (top, bottom) = (top.min(bottom), top.max(bottom));
    // Only the lines asked for: the whole history can be long.
    let lines = if flags.normal {
        crate::copy::snapshot_normal_rows(screen, top..bottom + 1)
    } else {
        crate::copy::snapshot_lines(screen, top..bottom + 1)
    };
    let width = usize::from(tmxr_term::screen_size(screen).1);
    let mut out = String::new();
    // As tmux's, the last cell's style carries over from line to line.
    let mut last = (Style::default(), crate::copy::Underline::NONE);
    for l in &lines {
        let take = if flags.join || flags.written_only {
            l.used
        } else {
            allocated(l.used, width)
        };
        let mut text = String::new();
        for c in l.cells().take(take).filter(|c| !c.symbol.is_empty()) {
            if flags.escapes {
                text.push_str(&sgr_change(last, (c.style, c.underline)));
                last = (c.style, c.underline);
            }
            text.push_str(&c.symbol);
        }
        if flags.keep_spaces || flags.join {
            out.push_str(&text);
        } else {
            out.push_str(text.trim_end_matches(' '));
        }
        if !(flags.join && l.wrapped) {
            out.push('\n');
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// The attributes tmux's -e writes, in its order (grid_string_cells_code):
/// each whether `style` and `underline` have it, and its SGR code, a code
/// over 9 written as its two digits apart, `4:n` for an underline style
/// other than a single line (which is 4) and so `5:3` for the overline,
/// as tmux writes it.
fn sgr_attrs(style: Style, underline: crate::copy::Underline) -> [(bool, u8); 13] {
    use vt1k::UnderlineStyle as U;
    let m = style.add_modifier;
    let line = |s: U| m.contains(Modifier::UNDERLINED) && underline.style == s;
    let single = m.contains(Modifier::UNDERLINED) && matches!(underline.style, U::Single | U::None);
    [
        (m.contains(Modifier::BOLD), 1),
        (m.contains(Modifier::DIM), 2),
        (m.contains(Modifier::ITALIC), 3),
        (single, 4),
        (m.contains(Modifier::SLOW_BLINK), 5),
        (m.contains(Modifier::REVERSED), 7),
        (m.contains(Modifier::HIDDEN), 8),
        (m.contains(Modifier::CROSSED_OUT), 9),
        (line(U::Double), 42),
        (line(U::Curly), 43),
        (line(U::Dotted), 44),
        (line(U::Dashed), 45),
        (underline.overline, 53),
    ]
}

/// The escapes taking a capture from cells styled `last` to `cell`, as
/// tmux's grid_string_cells_code: any attribute dropped, or the underline
/// colour going back to the default, resets all first; then the attributes
/// added, then each colour that changed (or, after a reset, that is not the
/// default), the underline colour last.
fn sgr_change(
    (last, last_under): (Style, crate::copy::Underline),
    (cell, under): (Style, crate::copy::Underline),
) -> String {
    let (mut was, is) = (sgr_attrs(last, last_under), sgr_attrs(cell, under));
    let mut codes = Vec::new();
    let colour_dropped =
        last_under.colour != vt1k::Color::Default && under.colour == vt1k::Color::Default;
    if colour_dropped || was.iter().zip(&is).any(|(w, i)| w.0 && !i.0) {
        codes.push("0".to_owned());
        was.fill((false, 0));
    }
    codes.extend(is.iter().zip(&was).filter(|(i, w)| i.0 && !w.0).map(
        |(&(_, code), _)| match code {
            0..=9 => code.to_string(),
            _ => format!("{}:{}", code / 10, code % 10),
        },
    ));
    let reset = codes.first().is_some_and(|c| c == "0");
    let mut out = String::new();
    if !codes.is_empty() {
        out = format!("\x1b[{}m", codes.join(";"));
    }
    for (new, old, base) in [(cell.fg, last.fg, 30), (cell.bg, last.bg, 40)] {
        let new = sgr_colour(new.unwrap_or(Color::Reset), base);
        let old = sgr_colour(old.unwrap_or(Color::Reset), base);
        if (!reset && new == old) || (reset && new == [base + 9]) {
            continue;
        }
        out.push_str(&sgr(&new));
    }
    // As tmux's grid_string_cells_us: nothing for the default colour.
    let us = |c: vt1k::Color| match c {
        vt1k::Color::Default => Vec::new(),
        vt1k::Color::Idx(i) => vec![58, 5, i],
        vt1k::Color::Rgb(r, g, b) => vec![58, 2, r, g, b],
    };
    let (new, old) = (us(under.colour), us(last_under.colour));
    if !new.is_empty() && (reset || new != old) {
        out.push_str(&sgr(&new));
    }
    out
}

/// One colour's SGR parameters, as tmux's grid_string_cells_fg / _bg:
/// `base` is 30 for the foreground and 40 for the background.
fn sgr_colour(c: Color, base: u8) -> Vec<u8> {
    match c {
        Color::Indexed(i @ 0..=7) => vec![base + i],
        Color::Indexed(i @ 8..=15) => vec![base + 60 + i - 8],
        Color::Indexed(i) => vec![base + 8, 5, i],
        Color::Rgb(r, g, b) => vec![base + 8, 2, r, g, b],
        _ => vec![base + 9],
    }
}

fn sgr(params: &[u8]) -> String {
    let params: Vec<String> = params.iter().map(u8::to_string).collect();
    format!("\x1b[{}m", params.join(";"))
}

/// `select-pane -d` / `-e`: turn `pane`'s input off or back on.
fn set_input_off(srv: &mut Server, pane: PaneId, off: bool) {
    if let Some(p) = srv.panes.get_mut(&pane) {
        p.input_off = off;
        let window = p.window;
        srv.mark_window_dirty(window);
    }
}

fn split_size(a: &Args) -> Result<Option<SplitSize>, String> {
    // -p N, tmux's older way to say -l N%, 0 to 100.
    if a.value('l').is_none()
        && let Some(p) = a.value('p')
    {
        return match p.parse::<u16>() {
            Ok(pc) if pc <= 100 => Ok(Some(SplitSize::Percent(pc))),
            _ => Err(format!("size {p}")),
        };
    }
    let Some(l) = a.value('l') else {
        return Ok(None);
    };
    let bad = || format!("bad size: {l}");
    Ok(Some(match l.strip_suffix('%') {
        Some(pc) => SplitSize::Percent(pc.parse().map_err(|_| bad())?),
        None => SplitSize::Cells(l.parse().map_err(|_| bad())?),
    }))
}

/// vim-tmux-navigator: pass the key to vim/hjkl/fzf in front, else move.
fn navigate(srv: &mut Server, ctx: &Ctx, a: &Args) -> Res {
    let (_, wid, pid) = target::pane(srv, ctx, a.value('t'))?;
    let zoomed = srv.windows.get(&wid).is_some_and(|w| w.zoomed);
    if let Some(key) = &ctx.key {
        let cmd = srv
            .panes
            .get(&pid)
            .and_then(|p| p.pty.foreground_command())
            .unwrap_or_default();
        let is_editor = srv.navigator.as_ref().is_some_and(|re| re.is_match(&cmd));
        if is_editor || (zoomed && srv.cfg.navigator.disable_when_zoomed) {
            srv.send_key_to_pane(pid, key);
            return Ok(());
        }
    }
    let to = if a.has('l') {
        match srv.windows[&wid].last_pane() {
            Some(l) => l,
            None => return Ok(()),
        }
    } else if let Some(d) = dir_flag(a) {
        let w = &srv.windows[&wid];
        let rects = crate::layout::pane_rects(&w.layout, w.cols, w.rows);
        match crate::layout::neighbour(&rects, pid, w.last_pane(), d, w.cols, w.rows) {
            Some(n) => n,
            None => return Ok(()),
        }
    } else {
        return Ok(());
    };
    srv.select_pane(to);
    Ok(())
}
