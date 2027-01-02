//! Session commands, and saving and restoring them.

use std::fmt::Write as _;

use tmxr_command::Parsed;
use tmxr_proto::ServerMsg;

use super::{
    Ctx,
    Outcome,
    attached_client,
    client_size,
    cwd_arg,
    list_item,
    session_env,
};
use crate::model::{
    ClientId,
    Environment,
    SessionId,
};
use crate::server::Server;
use crate::target;
use crate::vars::Vars;
use tmxr_command::Args;

pub(super) fn run(
    srv: &mut Server,
    ctx: &Ctx,
    p: &Parsed,
    out: &mut Outcome,
) -> Result<bool, String> {
    let a = &p.args;
    let pos = a.positional();
    match p.name() {
        "new-session" => {
            // -A: a session of that name already there is attached instead
            // (even with -d), as tmux's, -D as attach-session's -d.
            if a.has('A')
                && let Some(name) = a.value('s')
                && let Some(sid) = srv.sessions.values().find(|s| s.name == name).map(|s| s.id)
            {
                let others = Others::from_flags(a, 'D', 'X');
                attach_to(srv, ctx, a, sid, others, out)?;
                return Ok(true);
            }
            let flags = client_flags(a.value('f'))?;
            // -t: the new session joins a group, as tmux's: the group the
            // session -t names is in, else the group of that name; it is
            // named after the group unless -s names it.
            let group = a.value('t');
            if group.is_some() && (!pos.is_empty() || a.has('n')) {
                return Err("command or window name given with target".into());
            }
            let with = group.and_then(|t| target::session(srv, ctx, Some(t)).ok());
            let mut name = a.value('s').map(str::to_owned);
            if let Some(t) = group
                && name.is_none()
            {
                let prefix = match with {
                    Some(w) => srv.group_of(w).map_or(&srv.sessions[&w].name, |g| &g.name),
                    None => srv
                        .groups
                        .iter()
                        .find(|g| g.name == t)
                        .map_or(t, |g| &g.name),
                }
                .to_owned();
                if with.is_none() && crate::target::check_session_name(&prefix).is_err() {
                    return Err(format!("invalid session group: {t}"));
                }
                name = Some(srv.grouped_session_name(&prefix));
            }
            let (size, own_size) = new_session_size(srv, ctx, a)?;
            let cwd = cwd_arg(srv, ctx, None, a)
                .or_else(|| ctx.cwd.clone())
                .unwrap_or_else(crate::util::home_dir);
            // -e sets the new session's environment, after the client's
            // (none of it with -E).
            let mut env = if a.has('E') {
                Environment::default()
            } else {
                session_env(srv, ctx)
            };
            for (name, value) in super::env_flags(a)? {
                env.set(&name, Some(value));
            }
            let sid = srv.new_session(
                name,
                cwd,
                env,
                a.value('n').map(str::to_owned),
                Some(pos.to_vec()),
                size,
            )?;
            // -x / -y: the session keeps its size as its own default-size,
            // as tmux's.
            if let Some((w, h)) = own_size {
                let inherited = srv.cfg.session.clone();
                if let Some(session) = srv.sessions.get_mut(&sid) {
                    session.options.set(
                        "default-size",
                        Some(&format!("{w}x{h}")),
                        false,
                        &inherited,
                    )?;
                }
            }
            if let Some(t) = group {
                srv.join_group(sid, with, t);
            }
            // tmux's `NEW_SESSION_TEMPLATE`.
            super::print_new(srv, ctx, a, out, sid, None, "#{session_name}:");
            if !a.has('d') {
                if let Some(c) = ctx.client {
                    set_client_flags(srv, c, &flags);
                }
                match attached_client(srv, ctx) {
                    Some(c) => srv.switch_client(c, sid),
                    None => out.attach = Some(sid),
                }
            }
        }
        "attach-session" => {
            if srv.sessions.is_empty() {
                return Err("no sessions".into());
            }
            let sid = session_with_window(srv, ctx, a.value('t'), false)?;
            attach_to(srv, ctx, a, sid, Others::from_flags(a, 'd', 'x'), out)?;
        }
        "detach-client" => {
            // The target client, as tmux's: -t, else the caller attached,
            // else (from a shell) the best one.
            let target = match a.value('t') {
                Some(t) => Some(target_client(srv, ctx, t)?),
                None => super::display_client(srv, ctx),
            };
            let targets: Vec<ClientId> = if let Some(s) = a.value('s') {
                let sid = target::session(srv, ctx, Some(s))?;
                srv.clients
                    .values()
                    .filter(|c| c.att.as_ref().is_some_and(|x| x.session == sid))
                    .map(|c| c.id)
                    .collect()
            } else if a.has('a') {
                // Every client but the target.
                srv.clients
                    .values()
                    .filter(|c| c.att.is_some() && Some(c.id) != target)
                    .map(|c| c.id)
                    .collect()
            } else {
                target.into_iter().collect()
            };
            // -E: each runs a shell command in its place, before -P, as
            // tmux's. -P: their parent shells get SIGHUP too.
            if let Some(line) = a.value('E') {
                for c in targets {
                    srv.detach_and_exec(c, line);
                }
            } else if a.has('P') {
                hang_up(srv, &targets)?;
            } else {
                for c in targets {
                    srv.detach(c, "detached");
                }
            }
        }
        "has-session" => {
            target::session(srv, ctx, a.value('t'))?;
        }
        "kill-server" => srv.begin_exit(),
        "kill-session" => {
            let sid = target::session(srv, ctx, a.value('t'))?;
            // -C: the session's windows lose their alert flags in it, and
            // it lives on, as tmux's.
            if a.has('C') {
                let windows: Vec<_> = srv.sessions[&sid].windows.values().copied().collect();
                for w in windows {
                    if let Some(win) = srv.windows.get_mut(&w) {
                        win.forget_session(sid);
                    }
                }
                srv.mark_session_dirty(sid);
                return Ok(true);
            }
            if a.has('a') {
                let others: Vec<SessionId> =
                    srv.sessions.keys().copied().filter(|s| *s != sid).collect();
                for s in others {
                    srv.kill_session(s);
                }
            } else {
                srv.kill_session(sid);
            }
        }
        // The client started the server to run this; nothing is left to do.
        "start-server" => {}
        "lock-client" | "lock-session" | "lock-server" => {
            let clients: Vec<ClientId> = match p.name() {
                "lock-client" => vec![match a.value('t') {
                    Some(t) => target_client(srv, ctx, t)?,
                    None => super::display_client(srv, ctx).ok_or("no current client")?,
                }],
                "lock-session" => {
                    let sid = target::session(srv, ctx, a.value('t'))?;
                    clients_of(srv, |s| s == sid)
                }
                _ => clients_of(srv, |_| true),
            };
            srv.lock_clients(&clients)?;
        }
        "suspend-client" => {
            // From a shell, the best client, as tmux's target client.
            let c = match a.value('t') {
                Some(t) => target_client(srv, ctx, t)?,
                None => super::display_client(srv, ctx).ok_or("no current client")?,
            };
            if !job_control(srv, c) {
                return Err("suspend-client: the client has no job control (Windows)".into());
            }
            srv.send(c, ServerMsg::Suspend);
        }
        "list-clients" => {
            let only = a
                .value('t')
                .map(|t| target::session(srv, ctx, Some(t)))
                .transpose()?;
            for c in srv.clients.values() {
                let Some(att) = c
                    .att
                    .as_ref()
                    .filter(|a| only.is_none_or(|s| s == a.session))
                else {
                    continue;
                };
                let window = srv
                    .sessions
                    .get(&att.session)
                    .and_then(|s| s.current_window());
                let vars = Vars {
                    srv,
                    session: Some(att.session),
                    window,
                    pane: window.and_then(|w| srv.windows.get(&w)).map(|w| w.active),
                    client: Some(c.id),
                    kind: crate::vars::Kind::Unknown,
                };
                let line = list_item(a, &vars, || {
                    let session = srv
                        .sessions
                        .get(&att.session)
                        .map_or("", |s| s.name.as_str());
                    let term = c
                        .hello
                        .as_ref()
                        .and_then(|h| h.terminal.as_ref())
                        .map_or("", |t| t.term.as_str());
                    format!("{}: {session} [{}x{} {term}]", c.id, att.cols, att.rows)
                });
                if let Some(line) = line {
                    let _ = writeln!(out.stdout, "{line}");
                }
            }
        }
        "list-sessions" => {
            for s in srv
                .sessions_by_name()
                .iter()
                .filter_map(|s| srv.sessions.get(s))
            {
                let window = s.current_window();
                let vars = Vars {
                    srv,
                    session: Some(s.id),
                    window,
                    pane: window.and_then(|w| srv.windows.get(&w)).map(|w| w.active),
                    client: None,
                    kind: crate::vars::Kind::Session,
                };
                let line = list_item(a, &vars, || {
                    let attached = srv
                        .clients
                        .values()
                        .any(|c| c.att.as_ref().is_some_and(|a| a.session == s.id));
                    let group = srv
                        .group_of(s.id)
                        .map(|g| format!(" (group {})", g.name))
                        .unwrap_or_default();
                    format!(
                        "{}: {} windows{group}{}",
                        s.name,
                        s.windows.len(),
                        if attached { " (attached)" } else { "" }
                    )
                });
                if let Some(line) = line {
                    let _ = writeln!(out.stdout, "{line}");
                }
            }
        }
        "rename-session" => {
            let sid = target::session(srv, ctx, a.value('t'))?;
            let name = &pos[0];
            target::check_session_name(name)?;
            if srv
                .sessions
                .values()
                .any(|s| s.id != sid && &s.name == name)
            {
                return Err(format!("duplicate session: {name}"));
            }
            if let Some(s) = srv.sessions.get_mut(&sid) {
                s.name.clone_from(name);
            }
            srv.mark_session_dirty(sid);
        }
        "switch-client" => {
            // -c names the client; else the caller, or (from a command
            // client) the best attached one, as tmux's.
            let c = match a.value('c') {
                Some(spec) => target_client(srv, ctx, spec)?,
                None => super::display_client(srv, ctx).ok_or("no current client")?,
            };
            // -r: the client read-only (and ignoring its size) or back, as
            // tmux's.
            if a.has('r')
                && let Some(client) = srv.clients.get_mut(&c)
            {
                let ro = !client.rights.attach_read_only();
                client.ignore_size = ro;
                srv.set_attach_read_only(c, ro);
            }
            if let Some(table) = a.value('T') {
                // `root` and the client's default table are how it leaves
                // another, bound or not.
                let home = srv.clients.get(&c).and_then(|c| c.att.as_ref());
                if table != "root"
                    && !srv.keys.has_table(table)
                    && home.is_none_or(|a| srv.default_key_table(a.session) != table)
                {
                    return Err(format!("table {table} doesn't exist"));
                }
                if let Some(att) = srv.clients.get_mut(&c).and_then(|c| c.att.as_mut()) {
                    table.clone_into(&mut att.table);
                    // From now, for prefix-timeout, as tmux's
                    // `server_client_set_key_table`.
                    att.table_at = std::time::Instant::now();
                    att.dirty = true;
                }
                return Ok(true);
            }
            let cur = srv.clients[&c]
                .att
                .as_ref()
                .map(|x| x.session)
                .ok_or("not attached")?;
            let sid = if a.has('l') {
                srv.clients[&c]
                    .att
                    .as_ref()
                    .and_then(|x| x.last_session)
                    .filter(|s| srv.sessions.contains_key(s))
                    .ok_or("no last session")?
            } else if a.has('n') || a.has('p') {
                let ids = srv.sessions_by_name();
                let i = ids.iter().position(|s| *s == cur).unwrap_or(0);
                let n = ids.len();
                if a.has('n') {
                    ids[(i + 1) % n]
                } else {
                    ids[(i + n - 1) % n]
                }
            } else {
                session_with_window(srv, ctx, a.value('t'), a.has('Z'))?
            };
            // The switching client's variables, unless -E, as tmux's; a
            // read-only client gives the session none, whoever switches it.
            if !a.has('E') && !srv.read_only_run && !srv.client_read_only(c) {
                let env = srv.clients[&c]
                    .hello
                    .as_ref()
                    .map(|h| h.env.clone())
                    .unwrap_or_default();
                update_env(srv, sid, &env);
            }
            srv.switch_client(c, sid);
        }

        "resurrect-save" => {
            let path = crate::resurrect::save(srv)?;
            if let Some(c) = attached_client(srv, ctx) {
                srv.show_message(c, format!("saved sessions to {}", path.display()));
            }
        }
        "resurrect-restore" => {
            // Restored sessions are detached: default-size, as new ones.
            let size = srv.default_size().unwrap_or((80, 24));
            let done = crate::resurrect::restore(srv, size)?;
            if let Some(c) = attached_client(srv, ctx) {
                srv.show_message(c, done.message());
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The session a `-t` names, and a window or pane it names too made that
/// session's current window and its active pane, as tmux's switch-client
/// and attach-session do; `keep_zoom` (`-Z`) keeps a zoomed window zoomed.
fn session_with_window(
    srv: &mut Server,
    ctx: &Ctx,
    spec: Option<&str>,
    keep_zoom: bool,
) -> Result<SessionId, String> {
    let Some(spec) = spec.filter(|t| t.contains([':', '.', '%', '@']) || target::is_mouse(t))
    else {
        return target::session(srv, ctx, spec);
    };
    let (sid, wid, pid) = target::pane(srv, ctx, Some(spec))?;
    // The current window and its active pane are everyone's on the session.
    if srv.read_only_run {
        let shown = srv.sessions.get(&sid).and_then(|s| s.current_window()) == Some(wid)
            && srv.windows.get(&wid).is_some_and(|w| w.active == pid);
        return if shown {
            Ok(sid)
        } else {
            Err("the client is read-only".into())
        };
    }
    if srv.windows.get(&wid).is_some_and(|w| w.active != pid) {
        let zoom = srv.push_zoom(wid, false, keep_zoom);
        srv.select_pane(pid);
        srv.pop_zoom(wid, zoom);
    }
    if let Some(idx) = srv.sessions.get(&sid).and_then(|s| s.index_of(wid)) {
        srv.select_window(sid, idx)?;
    }
    Ok(sid)
}

/// An attached client by its id (`list-clients` shows them).
/// The attached clients whose session `on` accepts.
fn clients_of(srv: &Server, on: impl Fn(SessionId) -> bool) -> Vec<ClientId> {
    srv.clients
        .values()
        .filter(|c| c.att.as_ref().is_some_and(|a| on(a.session)))
        .map(|c| c.id)
        .collect()
}

/// A read-only list may name only its own client.
pub(super) fn target_client(srv: &Server, ctx: &Ctx, spec: &str) -> Result<ClientId, String> {
    let id = spec
        .trim_start_matches('=')
        .parse::<ClientId>()
        .ok()
        .filter(|id| srv.clients.get(id).is_some_and(|c| c.att.is_some()))
        .ok_or_else(|| format!("can't find client: {spec}"))?;
    if srv.read_only_run && ctx.client != Some(id) {
        return Err("the client is read-only".into());
    }
    Ok(id)
}

/// Columns and rows.
type Size = (u16, u16);

/// A new session's window size, as tmux's cmd_new_session: attached, the
/// client's terminal less its status row; detached, the global
/// `default-size` (80x24 if it does not parse), with -x / -y taking each
/// side (`-` the client's terminal's), no status row coming out of them.
/// With -x or -y, also the session's own `default-size`: each given side,
/// the other the size it got.
fn new_session_size(srv: &Server, ctx: &Ctx, a: &Args) -> Result<(Size, Option<Size>), String> {
    let terminal = || {
        ctx.client.and_then(|c| srv.clients.get(&c)).and_then(|c| {
            c.hello
                .as_ref()?
                .terminal
                .as_ref()
                .map(|t| (t.cols, t.rows))
        })
    };
    let side = |flag: char, fallback: u16, of_terminal: fn((u16, u16)) -> u16| match a.value(flag) {
        Some("-") => Ok(terminal().map_or(fallback, of_terminal)),
        Some(v) => v.parse::<u16>().ok().filter(|n| *n > 0).ok_or_else(|| {
            format!(
                "{} {v} is invalid",
                if flag == 'x' { "width" } else { "height" }
            )
        }),
        None => Ok(fallback),
    };
    let (dx, dy) = (side('x', 80, |t| t.0)?, side('y', 24, |t| t.1)?);
    let (has_x, has_y) = (a.value('x').is_some(), a.value('y').is_some());
    let size = if !a.has('d') && terminal().is_some() {
        client_size(srv, ctx)
    } else {
        let (sx, sy) = srv.default_size().unwrap_or((dx, dy));
        let sx = if has_x { dx } else { sx };
        let sy = if has_y { dy } else { sy };
        (sx.max(1), sy.max(1))
    };
    let own = (has_x || has_y).then_some((
        if has_x { dx } else { size.0 },
        if has_y { dy } else { size.1 },
    ));
    Ok((size, own))
}

/// Attach the command's client to `sid` (or switch it there), as
/// `attach-session` and `new-session -A` do: `detach_others` (`-d`, `-D`)
/// detaches the session's other clients, `-r` or `-f read-only` makes this
/// one read-only, `-c` sets the session's working directory, and unless `-E`
/// the session takes the client's `update-environment` variables (one the
/// client does not have is marked removed), as tmux's `environ_update`.
fn attach_to(
    srv: &mut Server,
    ctx: &Ctx,
    a: &Args,
    sid: SessionId,
    others: Others,
    out: &mut Outcome,
) -> Result<(), String> {
    let mut flags = client_flags(a.value('f'))?;
    flags.read_only |= a.has('r');
    if let Some(cwd) = cwd_arg(srv, ctx, None, a)
        && let Some(s) = srv.sessions.get_mut(&sid)
    {
        s.cwd = cwd;
    }
    if !a.has('E') && !srv.read_only_run && !ctx.client.is_some_and(|c| srv.client_read_only(c)) {
        update_env(srv, sid, &ctx.env);
    }
    if others != Others::Keep {
        let ids: Vec<ClientId> = srv
            .clients
            .values()
            .filter(|c| c.att.as_ref().is_some_and(|x| x.session == sid))
            .filter(|c| Some(c.id) != ctx.client)
            .map(|c| c.id)
            .collect();
        if others == Others::HangUp {
            hang_up(srv, &ids)?;
        } else {
            for c in ids {
                srv.detach(c, "detached");
            }
        }
    }
    if let Some(c) = ctx.client {
        set_client_flags(srv, c, &flags);
    }
    match attached_client(srv, ctx) {
        Some(c) => srv.switch_client(c, sid),
        None => out.attach = Some(sid),
    }
    Ok(())
}

/// What attaching does to the session's other clients: nothing, detach
/// them (`-d`, `-D`), or detach them and hang up their parent shells (`-x`,
/// `-X`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Others {
    Keep,
    Detach,
    HangUp,
}

impl Others {
    /// The choice the command's `detach` and `hang_up` flags make.
    fn from_flags(a: &Args, detach: char, hang_up: char) -> Self {
        if a.has(hang_up) {
            Self::HangUp
        } else if a.has(detach) {
            Self::Detach
        } else {
            Self::Keep
        }
    }
}

/// Whether client `c` said it has Unix job control (and so a parent it can
/// signal), in its hello.
fn job_control(srv: &Server, c: ClientId) -> bool {
    srv.clients
        .get(&c)
        .and_then(|c| c.hello.as_ref())
        .and_then(|h| h.terminal.as_ref())
        .is_some_and(|t| t.job_control)
}

/// Detach `clients` and have each send its parent process SIGHUP; refused,
/// with none detached, if one cannot (a Windows client has no SIGHUP).
fn hang_up(srv: &mut Server, clients: &[ClientId]) -> Result<(), String> {
    if clients.iter().any(|&c| !job_control(srv, c)) {
        return Err("a Windows client has no parent to send SIGHUP: none detached".into());
    }
    for &c in clients {
        srv.detach_and_hang_up(c);
    }
    Ok(())
}

/// Give session `sid` the `update-environment` variables of a client's
/// environment `env`, marking one it lacks removed: tmux's `environ_update`.
fn update_env(srv: &mut Server, sid: SessionId, env: &[(String, String)]) {
    let updates = super::updated_env(&srv.session_options(sid).update_environment, env);
    if let Some(s) = srv.sessions.get_mut(&sid) {
        for (name, value) in updates {
            s.env.set(&name, value);
        }
    }
}

/// The client flags `-f` asks for that tmxr has.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ClientFlags {
    /// `read-only`: it may look but not type. As in tmux, `!read-only`
    /// leaves a read-only client read-only, so it is never turned off.
    read_only: bool,
    /// `ignore-size` on or (`!ignore-size`) off; `None` leaves it.
    ignore_size: Option<bool>,
    /// `no-detach-on-destroy` on or off; `None` leaves it.
    no_detach_on_destroy: Option<bool>,
}

/// `-f`'s client flags, comma separated, each turned off by a leading `!`,
/// as tmux's `server_client_set_flags`; tmux's others are refused by name.
pub(super) fn client_flags(list: Option<&str>) -> Result<ClientFlags, String> {
    let mut flags = ClientFlags::default();
    for flag in list.into_iter().flat_map(|f| f.split(',')) {
        let flag = flag.trim();
        let (name, on) = flag.strip_prefix('!').map_or((flag, true), |n| (n, false));
        match name {
            "" => {}
            "read-only" => flags.read_only |= on,
            "ignore-size" => flags.ignore_size = Some(on),
            "no-detach-on-destroy" => flags.no_detach_on_destroy = Some(on),
            f => return Err(format!("unsupported client flag: {f}")),
        }
    }
    Ok(flags)
}

/// Give a client the flags asked for, resizing the windows when its size
/// stops or starts counting.
pub(super) fn set_client_flags(srv: &mut Server, client: ClientId, flags: &ClientFlags) {
    if flags.read_only {
        srv.set_attach_read_only(client, true);
    }
    let Some(c) = srv.clients.get_mut(&client) else {
        return;
    };
    if let Some(keep) = flags.no_detach_on_destroy {
        c.no_detach_on_destroy = keep;
    }
    let Some(ignore) = flags.ignore_size.filter(|i| *i != c.ignore_size) else {
        return;
    };
    c.ignore_size = ignore;
    // Whether a client's size counts depends on every attached client's
    // flag, so any session may change size.
    let sessions: Vec<SessionId> = srv.sessions.keys().copied().collect();
    for s in sessions {
        srv.size_session(s);
    }
}
