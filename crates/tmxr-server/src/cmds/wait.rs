//! `wait-for`: a command list waits on a channel for a signal or its lock,
//! or waits for a hook / `@` event (`-E`), from a command client, a bind or
//! anywhere else commands run.

use std::fmt::Write;
use std::time::Duration;

use tmxr_command::Parsed;

use super::{
    Ctx,
    Outcome,
};
use crate::jobs::{
    Job,
    Work,
};
use crate::server::Server;
use crate::waits::Wait;

pub(super) fn run(
    srv: &mut Server,
    _ctx: &Ctx,
    p: &Parsed,
    out: &mut Outcome,
) -> Result<bool, String> {
    if p.name() != "wait-for" {
        return Ok(false);
    }
    let a = &p.args;
    let name = a.positional()[0].clone();
    let event = a.has('E');
    let channel_op = a.has('S') || a.has('L') || a.has('U');

    if event && channel_op {
        return Err("wait-for: -E cannot be combined with -L, -S, or -U".into());
    }
    if a.has('l') && (a.value('w').is_some() || channel_op) {
        return Err("wait-for: -l cannot be combined with -w, -L, -S, or -U".into());
    }
    if a.value('w').is_some() && channel_op {
        return Err("wait-for: -w cannot be combined with -L, -S, or -U".into());
    }
    if !event && (a.value('F').is_some() || a.has('v')) {
        return Err("wait-for: -F and -v require -E".into());
    }

    if a.has('l') {
        for id in srv.waits.list(&name, event) {
            let _ = writeln!(out.stdout, "{id}");
        }
        return Ok(true);
    }

    if let Some(waiter) = a.value('w') {
        let (mut done, output) = srv.waits.wake_waiter(&name, waiter, event)?;
        done.output = output;
        srv.job_done(done);
        return Ok(true);
    }

    // The rest of the list waits as a job, queued on the channel or event.
    let wait = |w| Job {
        delay: Duration::ZERO,
        work: Work::Channel(w),
        session: None,
        rest: Vec::new(),
    };

    if event {
        out.job = Some(wait(Wait::Event {
            name,
            format: a.value('F').map(str::to_owned),
            verbose: a.has('v'),
        }));
    } else if a.has('S') {
        for done in srv.waits.signal(&name) {
            srv.job_done(done);
        }
    } else if a.has('U') {
        if let Some(done) = srv.waits.unlock(&name)? {
            srv.job_done(done);
        }
    } else if a.has('L') {
        if !srv.waits.lock(&name) {
            out.job = Some(wait(Wait::Lock(name)));
        }
    } else if !srv.waits.wait(&name) {
        out.job = Some(wait(Wait::Signal(name)));
    }
    Ok(true)
}
