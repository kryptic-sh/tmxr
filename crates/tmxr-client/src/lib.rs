//! The tmxr client.
//!
//! Sends one command to the server — starting the server first when the
//! command needs one — and either prints the reply (command clients) or, when
//! the server attaches it, turns the terminal over to the server: input events
//! go up, output bytes come down, until the server detaches it.
//! See `docs/architecture.md`.

mod spawn;
mod terminal;

use std::io::{
    self,
    IsTerminal,
    Read,
    Write,
};
use std::path::PathBuf;
use std::sync::{
    Arc,
    Mutex,
};
use std::time::{
    Duration,
    Instant,
};

use interprocess::local_socket::Stream;
use tmxr_proto::control::{
    ControlOp,
    ControlReply,
    read_control_reply,
    write_control_op,
};
use tmxr_proto::socket::{
    ENV_TMXR,
    Endpoint,
};
use tmxr_proto::{
    ClientMsg,
    Hello,
    PROTOCOL_VERSION,
    ServerMsg,
    TerminalInfo,
    read_msg,
    write_msg,
};

pub use spawn::SERVER_ARG;
pub use terminal::PROBE_WAIT;

/// Internal environment variable set on a client re-execed to reattach after a
/// server upgrade handoff so it waits for the replacement server to bind.
const ENV_WAIT_REATTACH: &str = "TMXR_WAIT_REATTACH";

/// What to run.
pub struct Options {
    pub endpoint: Endpoint,
    /// Command line after the global flags; empty means `new-session`.
    pub args: Vec<String>,
    /// `-f` config path, passed to a server this client starts.
    pub config: Option<PathBuf>,
}

/// Commands that start a server when none is running (tmux's
/// `CMD_STARTSERVER`).
fn starts_server(args: &[String]) -> bool {
    let Some(name) = args.first() else {
        return true;
    };
    matches!(
        tmxr_command::lookup(name).map(|c| c.name),
        Ok("new-session" | "resurrect-restore" | "start-server")
    )
}

/// Whether the command is `kill-server`, which a server speaking another
/// protocol cannot take: the client ends that server itself.
fn kills_server(args: &[String]) -> bool {
    args.first()
        .is_some_and(|name| tmxr_command::lookup(name).is_ok_and(|c| c.name == "kill-server"))
}

/// Whether the command would attach this terminal.
fn would_attach(args: &[String]) -> bool {
    if args.is_empty() {
        return true;
    }
    match tmxr_command::parse(args) {
        // `attach -d` still attaches; its -d detaches the other clients.
        Ok(p) => match p.name() {
            "new-session" => !p.args.has('d'),
            "attach-session" => true,
            _ => false,
        },
        Err(_) => false,
    }
}

/// Run the client; returns the process exit status.
pub fn run(opts: Options) -> io::Result<i32> {
    // Only inside one of this server's own panes, as tmux's
    // server_client_check_nested: a client may attach to another server.
    let nested = std::env::var(ENV_TMXR)
        .ok()
        .and_then(|v| tmxr_proto::socket::parse_tmxr_env(&v))
        .is_some_and(|(path, _, _)| path == opts.endpoint.path());
    if nested && would_attach(&opts.args) {
        eprintln!("sessions should be nested with care, unset ${ENV_TMXR} to force");
        return Ok(1);
    }
    let wait_reattach = std::env::var_os(ENV_WAIT_REATTACH).is_some();
    let stream = match connect(&opts.endpoint) {
        Ok(s) => s,
        Err(e) if is_no_server(&e) && (starts_server(&opts.args) || wait_reattach) => {
            if !wait_reattach {
                spawn::server(&opts.endpoint, opts.config.as_deref())?;
            }
            wait_for_server(&opts.endpoint)?
        }
        Err(e) if is_no_server(&e) => {
            eprintln!("no server running on {}", opts.endpoint.path().display());
            return Ok(1);
        }
        Err(e) => return Err(e),
    };
    let stdin_data = if tmxr_command::reads_stdin(&opts.args) {
        let mut data = Vec::new();
        io::stdin().read_to_end(&mut data)?;
        Some(data)
    } else {
        None
    };
    match session(
        stream,
        &opts.endpoint,
        opts.args.clone(),
        stdin_data.as_deref(),
        true,
    )? {
        SessionOutcome::Done(code) => Ok(code),
        SessionOutcome::Upgraded { old_pid } => {
            terminal::wait_for_exit(old_pid)?;
            spawn::server(&opts.endpoint, opts.config.as_deref())?;
            let new_stream = wait_for_server(&opts.endpoint)?;
            match session(
                new_stream,
                &opts.endpoint,
                opts.args,
                stdin_data.as_deref(),
                false,
            )? {
                SessionOutcome::Done(code) => Ok(code),
                SessionOutcome::Upgraded { .. } => Ok(1),
            }
        }
    }
}

/// Send a single frozen `TMXC` control request over a fresh connection and
/// read its reply.
fn send_control(endpoint: &Endpoint, op: &ControlOp) -> io::Result<ControlReply> {
    // Its callers fall back where the old server cannot answer, so a refusal
    // is told here.
    let mut stream = connect(endpoint).inspect_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            eprintln!("{e}");
        }
    })?;
    write_control_op(&mut stream, op).map_err(|e| io::Error::other(e.to_string()))?;
    read_control_reply(&mut stream).map_err(|e| io::Error::other(e.to_string()))
}

enum SessionOutcome {
    Done(i32),
    Upgraded { old_pid: u32 },
}

fn is_no_server(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// Connect to the server at `endpoint`. Every connection the client makes is
/// made here, so nothing is sent to a server before it is checked
/// ([`Endpoint::check_server`]). A refusal is never [`is_no_server`].
fn connect(endpoint: &Endpoint) -> io::Result<Stream> {
    endpoint.check_socket_dir()?;
    let stream = endpoint.connect()?;
    endpoint.check_server(&stream)?;
    Ok(stream)
}

fn wait_for_server(endpoint: &Endpoint) -> io::Result<Stream> {
    let deadline = Instant::now() + tmxr_proto::SPAWN_TIMEOUT;
    let mut delay = Duration::from_millis(10);
    loop {
        match connect(endpoint) {
            Ok(s) => return Ok(s),
            Err(e) if is_no_server(&e) && Instant::now() < deadline => {
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(200));
            }
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("server did not start on {}: {e}", endpoint.path().display()),
                ));
            }
        }
    }
}

/// Whether this client runs in a terminal it could attach.
fn in_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn hello() -> Hello {
    let terminal = in_terminal()
        .then(|| terminal::window_size().ok())
        .flatten()
        .map(|(cols, rows, xpixel, ypixel)| TerminalInfo {
            cols,
            rows,
            xpixel,
            ypixel,
            term: std::env::var("TERM").unwrap_or_default(),
            job_control: cfg!(unix),
            tty: terminal::tty_name(),
            // Read through ttyr's reader where it reads the terminal's
            // bytes; not by a Windows console handing over key records,
            // which is asked only its probe's questions at attach.
            colour_answers: terminal::reads_vt(),
        });
    let mut env = tmxr_term::env::vars();
    env.retain(|(k, _)| k != ENV_WAIT_REATTACH);
    Hello {
        protocol: PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").into(),
        cwd: std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        pid: std::process::id(),
        env,
        terminal,
    }
}

fn session(
    stream: Stream,
    endpoint: &Endpoint,
    args: Vec<String>,
    stdin_data: Option<&[u8]>,
    allow_upgrade: bool,
) -> io::Result<SessionOutcome> {
    // Read here and written by this thread and the input thread, as `&Stream`
    // reads and writes.
    let conn = Arc::new(stream);
    let (mut recv, mut send) = (&*conn, &*conn);
    let to_io = |e: tmxr_proto::ProtoError| io::Error::other(e.to_string());
    let kill_server = kills_server(&args);
    let hello = hello();
    let size = hello.terminal.as_ref().map(|t| (t.cols, t.rows));
    write_msg(&mut send, &ClientMsg::Hello(hello)).map_err(to_io)?;
    // `load-buffer -` reads this process's standard input: all of it goes
    // ahead of the command, in pieces a frame holds (one, empty, for none).
    if let Some(data) = stdin_data {
        let mut pieces = data.chunks(tmxr_proto::STDIN_PIECE).peekable();
        if pieces.peek().is_none() {
            write_msg(&mut send, &ClientMsg::Stdin(Vec::new())).map_err(to_io)?;
        }
        for piece in pieces {
            write_msg(&mut send, &ClientMsg::Stdin(piece.to_vec())).map_err(to_io)?;
        }
    }
    write_msg(&mut send, &ClientMsg::Command(args)).map_err(to_io)?;

    let mut send = Some(Arc::clone(&conn));
    // Shared with the input thread once attached, to report a resume.
    let mut writer: Option<terminal::Sender> = None;
    let mut input: Option<terminal::Input> = None;
    let mut term: Option<terminal::Guard> = None;
    // The kitty keyboard flags the server last asked for, which the
    // terminal is asked for again after a suspend or a lock; none until it
    // says, which it does only once told the terminal speaks the protocol.
    let mut keyboard_flags: Option<u8> = None;
    let mut stdout = io::stdout().lock();
    loop {
        let Ok(Some(msg)) = read_msg::<_, ServerMsg>(&mut recv) else {
            drop(term.take());
            if send.is_none() {
                eprintln!("[lost server]");
            } else {
                eprintln!("server closed the connection");
            }
            return Ok(SessionOutcome::Done(1));
        };
        match msg {
            ServerMsg::Hello {
                protocol,
                version,
                pid,
            } => {
                // A server from before an upgrade refuses every command,
                // `kill-server` too. Ask it via the frozen `TMXC` control
                // frame first so pane holders close cleanly; fall back to
                // ending the server by PID for pre-TMXC servers.
                if protocol != PROTOCOL_VERSION && kill_server {
                    if let Ok(ControlReply::Ok) = send_control(endpoint, &ControlOp::KillServer) {
                        return match terminal::wait_for_exit(pid) {
                            Ok(()) => Ok(SessionOutcome::Done(0)),
                            Err(e) => {
                                eprintln!("kill-server: server {version} (pid {pid}): {e}");
                                Ok(SessionOutcome::Done(1))
                            }
                        };
                    }
                    return match terminal::end_server(pid) {
                        Ok(()) => Ok(SessionOutcome::Done(0)),
                        Err(e) => {
                            eprintln!("kill-server: server {version} (pid {pid}): {e}");
                            Ok(SessionOutcome::Done(1))
                        }
                    };
                }
                // Upwards-only upgrade: when this client speaks a newer
                // protocol than the running server, ask the server to hand off
                // its state and holders via the frozen `TMXC` control frame.
                if allow_upgrade && protocol < PROTOCOL_VERSION {
                    match send_control(
                        endpoint,
                        &ControlOp::Upgrade {
                            client_protocol: PROTOCOL_VERSION,
                        },
                    ) {
                        Ok(ControlReply::Ok) => {
                            return Ok(SessionOutcome::Upgraded { old_pid: pid });
                        }
                        Ok(ControlReply::Refused(reason)) => {
                            eprintln!("server upgrade refused: {reason}");
                        }
                        Err(_) => {}
                    }
                }
                if protocol != PROTOCOL_VERSION {
                    eprintln!(
                        "server {version} speaks protocol {protocol}, this client {} speaks {PROTOCOL_VERSION}",
                        env!("CARGO_PKG_VERSION")
                    );
                }
            }
            ServerMsg::Attached => {
                if let Some(s) = send.take() {
                    let mut keys = terminal::Keys::open()?;
                    let (guard, mut first) = terminal::Guard::enter(&mut keys)?;
                    // After raw mode, which turns the Windows console's
                    // resize records on; behind what was read meanwhile,
                    // as it is looked at after them.
                    first.extend(keys.resized_since(size));
                    let (fg, bg) = guard.colours();
                    let keyboard = guard.keyboard();
                    term = Some(guard);
                    write_msg(&mut &*s, &ClientMsg::TerminalColours { fg, bg }).map_err(to_io)?;
                    // The server tells a kitty terminal its flags once it
                    // knows; until then the terminal is asked for none.
                    write_msg(&mut &*s, &ClientMsg::Keyboard(keyboard)).map_err(to_io)?;
                    let shared = Arc::new(Mutex::new(s));
                    input = Some(terminal::spawn_input(Arc::clone(&shared), keys, first)?);
                    writer = Some(shared);
                }
            }
            ServerMsg::Output(bytes) => match &term {
                Some(t) => t.write_frame(&mut stdout, &bytes)?,
                None => {
                    stdout.write_all(&bytes)?;
                    stdout.flush()?;
                }
            },
            ServerMsg::CommandResult {
                status,
                stdout: out,
                stderr,
            } => {
                drop(term.take());
                if !out.is_empty() {
                    print!("{out}");
                }
                if !stderr.is_empty() {
                    eprintln!("{}", stderr.trim_end());
                }
                return Ok(SessionOutcome::Done(status));
            }
            // Only an attached client is given a command to run: from a
            // server that has not attached this one, it is not run.
            ServerMsg::Detached {
                reason,
                exec: Some(argv),
                ..
            } if send.is_none() => {
                drop(term.take());
                let upgrading = reason == "server upgrading";
                let extra_env = upgrading.then_some((ENV_WAIT_REATTACH, "1"));
                return terminal::exec(&argv, !upgrading, extra_env).map(SessionOutcome::Done);
            }
            ServerMsg::Detached { reason, hangup, .. } => {
                drop(term.take());
                println!("[{reason}]");
                if hangup {
                    terminal::hang_up_parent()?;
                }
                return Ok(SessionOutcome::Done(0));
            }
            ServerMsg::Suspend => {
                // Hand the terminal back to the shell while stopped.
                hand_over(
                    &mut term,
                    input.as_ref(),
                    writer.as_ref(),
                    &mut keyboard_flags,
                    || terminal::suspend().map(|()| ClientMsg::Resumed),
                )?;
            }
            ServerMsg::Lock { command } => {
                // The lock command reads the keys (a password), so the
                // input thread must not.
                hand_over(
                    &mut term,
                    input.as_ref(),
                    writer.as_ref(),
                    &mut keyboard_flags,
                    || {
                        Ok(match terminal::run_lock(&command) {
                            Ok(()) => ClientMsg::Resumed,
                            Err(why) => ClientMsg::LockFailed(why),
                        })
                    },
                )?;
            }
            ServerMsg::Mouse(mode) => {
                if let Some(t) = &term {
                    t.set_mouse(mode)?;
                }
            }
            ServerMsg::FocusEvents(on) => {
                if let Some(t) = &term {
                    t.set_focus_events(on)?;
                }
            }
            ServerMsg::KeyboardFlags(flags) => {
                keyboard_flags = Some(flags);
                // The reader is told whether the protocol is on before its
                // next read, without pausing the input thread.
                if let Some(t) = &mut term
                    && let Some(on) = t.set_keyboard_flags(flags)?
                    && let Some(input) = &input
                {
                    input.set_kitty_keyboard(on)?;
                }
            }
            ServerMsg::ExtendedKeys(on) => {
                // The server asks only a client that said it can
                // (`KeyboardReport::modify_other_keys`); a Windows client
                // reading console key records says not, and refuses the
                // mode if asked anyway, which is reported and leaves it
                // attached. A failed write is an error.
                if let Some(t) = &term
                    && let Err(e) = t.set_extended_keys(on)
                {
                    if e.kind() != io::ErrorKind::Unsupported {
                        return Err(e);
                    }
                    eprintln!("[{e}]");
                }
            }
        }
    }
}

/// Give the terminal to `run` (a suspend, the lock command) and take it
/// back, asking it again what it speaks and for the kitty keyboard `flags`
/// the server last sent ([`terminal::Guard::hand_over`]); then tell the
/// server its colours and what its keyboard speaks where they changed
/// (forgetting `flags` where the keyboard did: the server says them, and
/// modifyOtherKeys, again from what it decides), that it is back with the
/// message `run` returns, and the input read as the terminal answered,
/// after a resize meanwhile that the reader did not see. The input
/// thread is paused throughout, so what is typed meanwhile goes to
/// whatever `run` hands the terminal to, and nothing it reads after
/// overtakes that input. Does nothing with no input thread (not attached).
fn hand_over(
    term: &mut Option<terminal::Guard>,
    input: Option<&terminal::Input>,
    writer: Option<&terminal::Sender>,
    flags: &mut Option<u8>,
    run: impl FnOnce() -> io::Result<ClientMsg>,
) -> io::Result<()> {
    let (Some(guard), Some(input), Some(writer)) = (term.as_mut(), input, writer) else {
        return Ok(());
    };
    let mut paused = input.pause()?;
    let (colours, keyboard) = (guard.colours(), guard.keyboard());
    let size = paused.size().ok();
    let (back, mut early) = guard.hand_over(&mut paused, *flags, run)?;
    // A Windows console makes no resize record with raw mode off, as it is
    // while `run` has it; on Unix the reader saw it, and the server takes
    // the size twice.
    early.extend(paused.resized_since(size));
    // The server keeps the terminal's colours and keyboard from attach:
    // tell it of new ones, as attaching does.
    let (fg, bg) = guard.colours();
    let recoloured = colours != (fg, bg);
    let rekeyed = Some(guard.keyboard()).filter(|now| *now != keyboard);
    if rekeyed.is_some() {
        *flags = None;
    }
    {
        let mut w = &**writer
            .lock()
            .map_err(|_| io::Error::other("input thread panicked"))?;
        let to_io = |e: tmxr_proto::ProtoError| io::Error::other(e.to_string());
        if recoloured {
            write_msg(&mut w, &ClientMsg::TerminalColours { fg, bg }).map_err(to_io)?;
        }
        if let Some(keyboard) = rekeyed {
            write_msg(&mut w, &ClientMsg::Keyboard(keyboard)).map_err(to_io)?;
        }
        write_msg(&mut w, &back?).map_err(to_io)?;
    }
    if early.is_empty() {
        return Ok(());
    }
    let pixels = if early
        .iter()
        .any(|e| matches!(e, ttyr::event::Event::Resize(..)))
    {
        paused.pixel_size()
    } else {
        (0, 0)
    };
    terminal::forward(writer, early, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn which_commands_start_or_attach() {
        assert!(starts_server(&[]));
        assert!(starts_server(&v(&["new", "-s", "x"])));
        assert!(!starts_server(&v(&["ls"])));
        assert!(!starts_server(&v(&["attach"])));
        assert!(would_attach(&[]));
        assert!(would_attach(&v(&["attach", "-t", "x"])));
        assert!(would_attach(&v(&["attach", "-d"])));
        assert!(!would_attach(&v(&["new", "-d"])));
        assert!(!would_attach(&v(&["new", "-ds", "bg"])));
        assert!(!would_attach(&v(&["split-window", "-h"])));
    }
}
