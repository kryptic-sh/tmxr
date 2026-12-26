//! `set-hook` and `show-hooks`.

use std::collections::BTreeMap;

use tmxr_command::Parsed;

use super::{
    Ctx,
    Outcome,
};
use crate::hooks::{
    HookScope,
    HookTable,
    MonitorHook,
    MonitorScope,
    MonitorTable,
};
use crate::server::Server;
use crate::target;

pub(super) fn run(
    srv: &mut Server,
    ctx: &Ctx,
    p: &Parsed,
    out: &mut Outcome,
) -> Result<bool, String> {
    let a = &p.args;
    let pos = a.positional();
    match p.name() {
        "set-hook" => {
            if let Some(spec) = a.value('B') {
                if a.has('E') || a.has('R') {
                    return Err("set-hook: -B cannot be combined with -E or -R".into());
                }
                return set_monitor_hook(srv, ctx, a, pos, spec).map(|()| true);
            }
            if a.has('E') {
                if a.has('u') || a.has('R') {
                    return Err("set-hook: -E cannot be combined with -u or -R".into());
                }
                if pos.len() > 1 {
                    return Err("set-hook -E: too many arguments".into());
                }
                let name = pos
                    .first()
                    .ok_or_else(|| "set-hook -E: missing event name".to_owned())?;
                if !crate::hooks::is_user_hook(name) {
                    return Err("event name must start with @".into());
                }
                let scope = event_scope(srv, ctx, a)?;
                srv.queue_hook(name, ctx.clone(), scope);
                return Ok(true);
            }
            let name = pos
                .first()
                .ok_or_else(|| "set-hook: missing hook name".to_owned())?;
            if !crate::hooks::known(name) {
                return Err(format!("unknown hook: {name}"));
            }
            if a.has('R') {
                if a.has('u') {
                    return Err("set-hook: -R cannot be combined with -u".into());
                }
                if pos.len() > 1 {
                    return Err("set-hook -R: too many arguments".into());
                }
                let scope = event_scope(srv, ctx, a)?;
                srv.queue_hook(name, ctx.clone(), scope);
                return Ok(true);
            }
            let table = hooks_mut(srv, ctx, a)?;
            if a.has('u') {
                if pos.len() > 1 {
                    return Err("set-hook -u: too many arguments".into());
                }
                table.remove(name);
            } else {
                let cmd = pos
                    .get(1)
                    .ok_or_else(|| format!("set-hook {name}: no command"))?;
                let list = table.entry(name.clone()).or_default();
                if !a.has('a') {
                    list.clear();
                }
                list.push(cmd.clone());
            }
        }
        "show-hooks" => super::scoped::show_hooks_command(srv, ctx, a, out)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn set_monitor_hook(
    srv: &mut Server,
    ctx: &Ctx,
    a: &tmxr_command::Args,
    pos: &[String],
    spec: &str,
) -> Result<(), String> {
    let scope = monitor_scope(srv, ctx, a)?;
    if a.has('u') {
        if !pos.is_empty() {
            return Err("set-hook -u -B: too many arguments".into());
        }
        let name = spec.split(':').next().unwrap_or(spec);
        if !crate::hooks::is_user_hook(name) {
            return Err("monitor hook name must start with @".into());
        }
        let table = monitor_table_mut(srv, scope)?;
        table.remove(name);
        return Ok(());
    }
    if pos.len() > 1 {
        return Err("set-hook -B: too many arguments".into());
    }
    let (name, what, format) = crate::hooks::parse_monitor_spec(spec)?;
    let hook = MonitorHook {
        name: name.clone(),
        what,
        format,
        true_only: a.has('T'),
        last_values: BTreeMap::new(),
        fire_count: 0,
        fire_time: None,
    };
    monitor_table_mut(srv, scope)?.insert(name.clone(), hook);
    if let Some(cmd) = pos.first() {
        let table = hooks_for_scope_mut(srv, scope)?;
        let list = table.entry(name.clone()).or_default();
        if !a.has('a') {
            list.clear();
        }
        list.push(cmd.clone());
    }
    srv.seed_monitor_hook(scope, &name);
    Ok(())
}

fn event_scope(srv: &Server, ctx: &Ctx, a: &tmxr_command::Args) -> Result<HookScope, String> {
    let t = a.value('t');
    if t.is_none() && !a.has('p') && !a.has('w') {
        return Ok(HookScope::default());
    }
    if a.has('p') {
        let (sid, wid, pid) = target::pane(srv, ctx, t)?;
        return Ok(HookScope {
            session: Some(sid),
            window: Some(wid),
            pane: Some(pid),
        });
    }
    if a.has('w') {
        let (sid, _, wid) = target::window(srv, ctx, t)?;
        return Ok(HookScope {
            session: Some(sid),
            window: Some(wid),
            pane: None,
        });
    }
    let sid = target::session(srv, ctx, t)?;
    Ok(HookScope {
        session: Some(sid),
        window: None,
        pane: None,
    })
}

fn monitor_scope(srv: &Server, ctx: &Ctx, a: &tmxr_command::Args) -> Result<MonitorScope, String> {
    let t = a.value('t');
    if a.has('g') {
        return Ok(MonitorScope::Global);
    }
    if a.has('p') {
        let (_, _, pid) = target::pane(srv, ctx, t)?;
        return Ok(MonitorScope::Pane(pid));
    }
    if a.has('w') {
        let (_, _, wid) = target::window(srv, ctx, t)?;
        return Ok(MonitorScope::Window(wid));
    }
    let sid = target::session(srv, ctx, t)?;
    Ok(MonitorScope::Session(sid))
}

fn monitor_table_mut(srv: &mut Server, scope: MonitorScope) -> Result<&mut MonitorTable, String> {
    match scope {
        MonitorScope::Global => Ok(&mut srv.monitor_hooks),
        MonitorScope::Session(sid) => Ok(&mut srv
            .sessions
            .get_mut(&sid)
            .ok_or("no such session")?
            .monitor_hooks),
        MonitorScope::Window(wid) => Ok(&mut srv
            .windows
            .get_mut(&wid)
            .ok_or("no such window")?
            .monitor_hooks),
        MonitorScope::Pane(pid) => {
            Ok(&mut srv.panes.get_mut(&pid).ok_or("no such pane")?.monitor_hooks)
        }
    }
}

fn hooks_for_scope_mut(srv: &mut Server, scope: MonitorScope) -> Result<&mut HookTable, String> {
    match scope {
        MonitorScope::Global => Ok(&mut srv.hooks),
        MonitorScope::Session(sid) => {
            Ok(&mut srv.sessions.get_mut(&sid).ok_or("no such session")?.hooks)
        }
        MonitorScope::Window(wid) => {
            Ok(&mut srv.windows.get_mut(&wid).ok_or("no such window")?.hooks)
        }
        MonitorScope::Pane(pid) => Ok(&mut srv.panes.get_mut(&pid).ok_or("no such pane")?.hooks),
    }
}

/// The table a command means: the global one with `-g`, the target pane's
/// with `-p`, its window's with `-w`, else the target session's.
fn hooks_mut<'s>(
    srv: &'s mut Server,
    ctx: &Ctx,
    a: &tmxr_command::Args,
) -> Result<&'s mut HookTable, String> {
    let scope = monitor_scope(srv, ctx, a)?;
    hooks_for_scope_mut(srv, scope)
}
