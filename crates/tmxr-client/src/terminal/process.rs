//! The client's process: the lock command, job control, its tty, exec.

use std::io;

/// Run the lock command in the terminal and wait for it (`lock-client`), as
/// tmux runs `lock-command` with `/bin/sh -c`; an error says why it did not
/// unlock cleanly.
pub fn run_lock(command: &str) -> Result<(), String> {
    #[cfg(unix)]
    let status = tmxr_term::child::command("/bin/sh")
        .arg("-c")
        .arg(command)
        .status();
    #[cfg(windows)]
    let status = {
        use std::os::windows::process::CommandExt as _;
        // Raw, as cmd parses its own command line rather than argv.
        tmxr_term::child::command("cmd")
            .arg("/C")
            .raw_arg(command)
            .status()
    };
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("lock-command {command:?} exited with {s}")),
        Err(e) => Err(format!("lock-command {command:?}: {e}")),
    }
}

/// Stop this process until the shell continues it (`suspend-client`), as
/// `C-z` stops a program; returns once it runs again.
#[cfg(unix)]
pub fn suspend() -> io::Result<()> {
    // SAFETY: `raise` only sends a signal to this process; SIGTSTP's default
    // action stops it until SIGCONT.
    if unsafe { libc::raise(libc::SIGTSTP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The terminal on standard input, as tmux's client takes
/// `ttyname(STDIN_FILENO)` for `#{client_tty}`; empty when it has none.
#[cfg(unix)]
pub fn tty_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: `ttyname_r` writes at most `buf.len()` bytes, its NUL
    // included, into `buf`, which outlives the call.
    let failed = unsafe { libc::ttyname_r(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
    if failed != 0 {
        return String::new();
    }
    std::ffi::CStr::from_bytes_until_nul(&buf)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A Windows console has no device name, so `#{client_tty}` is empty, as
/// tmux's for a client without a tty.
#[cfg(windows)]
pub fn tty_name() -> String {
    String::new()
}

/// Send this process's parent (the shell it ran from) SIGHUP, which usually
/// closes the terminal too (`detach-client -P`).
#[cfg(unix)]
pub fn hang_up_parent() -> io::Result<()> {
    // SAFETY: `kill` only sends a signal; `getppid` cannot fail.
    if unsafe { libc::kill(libc::getppid(), libc::SIGHUP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// How long [`end_server`] waits for the server to go: it saves its
/// sessions on the way out.
const SERVER_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// End the server process `pid` and wait for it to go, for `kill-server`
/// against a server that speaks another protocol and so takes no command.
/// On Unix it is sent SIGTERM, which every tmxr server takes as
/// `kill-server` (saving its sessions first).
#[cfg(unix)]
pub fn end_server(pid: u32) -> io::Result<()> {
    let raw_pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    // SAFETY: `kill` only sends a signal.
    if unsafe { libc::kill(raw_pid, libc::SIGTERM) } != 0 {
        return Err(io::Error::last_os_error());
    }
    wait_for_exit(pid)
}

/// Wait for server process `pid` to exit (after asking it to upgrade or shut
/// down via the frozen control frame).
#[cfg(unix)]
pub fn wait_for_exit(pid: u32) -> io::Result<()> {
    if pid == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid server pid 0",
        ));
    }
    let raw_pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    let deadline = std::time::Instant::now() + SERVER_EXIT_WAIT;
    loop {
        // Signal 0 checks the process is still there, sending nothing.
        // SAFETY: `kill` with signal 0 only probes process existence.
        if unsafe { libc::kill(raw_pid, 0) } != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(err);
        }
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::other(format!("server {pid} did not exit")));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// [`end_server`] on Windows, where another process cannot ask the server
/// to exit: it is terminated, so it makes no exit save (its sessions keep
/// the last periodic one).
#[cfg(windows)]
pub fn end_server(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{
        CloseHandle,
        WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess,
        PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE,
        TerminateProcess,
        WaitForSingleObject,
    };
    // SAFETY: OpenProcess takes plain values and returns a handle or null.
    let process = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let wait = u32::try_from(SERVER_EXIT_WAIT.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: `process` is the open handle just returned, closed once here.
    let ended = unsafe {
        let ended = TerminateProcess(process, 1) != 0
            && WaitForSingleObject(process, wait) == WAIT_OBJECT_0;
        CloseHandle(process);
        ended
    };
    if ended {
        Ok(())
    } else {
        Err(io::Error::other(format!("server {pid} did not exit")))
    }
}

/// Wait for server process `pid` to exit (after asking it to upgrade or shut
/// down via the frozen control frame).
#[cfg(windows)]
pub fn wait_for_exit(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{
        CloseHandle,
        ERROR_INVALID_PARAMETER,
        WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess,
        PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };
    if pid == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid server pid 0",
        ));
    }
    // SAFETY: OpenProcess takes plain values and returns a handle or null.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(());
        }
        return Err(err);
    }
    let wait = u32::try_from(SERVER_EXIT_WAIT.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: `process` is the open handle just returned, closed once here.
    let ended = unsafe {
        let ended = WaitForSingleObject(process, wait) == WAIT_OBJECT_0;
        CloseHandle(process);
        ended
    };
    if ended {
        Ok(())
    } else {
        Err(io::Error::other(format!("server {pid} did not exit")))
    }
}

/// Run `argv` in this client's place (`detach-client -E`, or upgrade
/// reattach). When `set_shell` is true (`detach-client -E`), sets `SHELL` to
/// `argv[0]`, as tmux's `client_exec` does; upgrade reattach leaves `SHELL`
/// untouched and passes `extra_env`.
#[cfg(unix)]
pub fn exec(argv: &[String], set_shell: bool, extra_env: Option<(&str, &str)>) -> io::Result<i32> {
    use std::os::unix::process::CommandExt as _;
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::other("empty command"))?;
    let mut cmd = tmxr_term::child::command(program);
    cmd.args(args);
    if set_shell {
        cmd.env("SHELL", program);
    }
    if let Some((k, v)) = extra_env {
        cmd.env(k, v);
    }
    Err(cmd.exec())
}

/// Run `argv` for this client (`detach-client -E`, or upgrade reattach) and
/// exit with its status: Windows cannot replace a running process, as tmux's
/// `client_exec` does.
#[cfg(windows)]
pub fn exec(argv: &[String], set_shell: bool, extra_env: Option<(&str, &str)>) -> io::Result<i32> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::other("empty command"))?;
    let mut cmd = tmxr_term::child::command(program);
    cmd.args(args);
    if set_shell {
        cmd.env("SHELL", program);
    }
    if let Some((k, v)) = extra_env {
        cmd.env(k, v);
    }
    let status = cmd.status()?;
    Ok(status.code().unwrap_or(1))
}

/// Windows has no SIGHUP; the server does not ask a client without job
/// control, so reaching this is a protocol error.
#[cfg(windows)]
pub fn hang_up_parent() -> io::Result<()> {
    Err(io::Error::other(
        "detach-client -P is not supported on Windows",
    ))
}

/// Windows has no job control; the server does not ask a client that said
/// so in its hello, so reaching this is a protocol error.
#[cfg(windows)]
pub fn suspend() -> io::Result<()> {
    Err(io::Error::other(
        "suspend-client is not supported on Windows",
    ))
}
