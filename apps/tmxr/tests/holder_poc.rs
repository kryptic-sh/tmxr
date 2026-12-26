//! Integration tests for `tmxr __holder <ENDPOINT>`
//! (`docs/pane-holders.md`): the real `tmxr` binary speaking
//! the versioned `tmxr_proto::holder` protocol.

use std::path::{
    Path,
    PathBuf,
};
use std::process::{
    Child,
    Stdio,
};
use std::sync::atomic::{
    AtomicUsize,
    Ordering,
};
use std::sync::mpsc::{
    Sender,
    channel,
};
use std::sync::{
    Arc,
    Mutex,
};
use std::time::{
    Duration,
    Instant,
};

use interprocess::local_socket::Stream;
use tmxr_proto::holder::{
    FromHolder,
    HOLDER_PROTOCOL_VERSION,
    HolderCaps,
    ModesRecord,
    PipeRequest,
    SpawnRequest,
    ToHolder,
    read_holder_msg,
    write_holder_msg,
};
use tmxr_proto::socket::Endpoint;

/// How long any one wait in a test may take before it fails.
const WAIT: Duration = Duration::from_secs(30);
/// How long a whole test may take: past it, the [`Watchdog`] kills the
/// holder, which ends any read the test is blocked in, and the test fails.
const TEST_LIMIT: Duration = Duration::from_secs(120);
/// How long the shell waits before printing its late line, in seconds.
const LATE_DELAY_SECS: u64 = 1;
/// How long the test stays disconnected: five times [`LATE_DELAY_SECS`], so
/// the late line is written while nothing is connected.
const DISCONNECTED: Duration = Duration::from_secs(LATE_DELAY_SECS * 5);

/// Test ownership token sent in `ToHolder::Hello`.
const TEST_TOKEN: [u8; 16] = *b"tmxr-test-token!";

/// The variable the shell's markers are made from: a command line names it,
/// its output has the value, so a command echoed back never matches.
const MARK_VAR: &str = "TMXR_POC_MARK";
/// What the shell's prompt starts with (`PS1` on Unix, `PROMPT` for cmd),
/// so the test can wait for it before typing: an Enter sent to cmd before
/// its first read can be held by ConPTY (docs/testing.md).
const PROMPT: &str = "tmxr-ready>";

#[cfg(unix)]
fn shell() -> Vec<String> {
    vec!["/bin/sh".into()]
}

#[cfg(windows)]
fn shell() -> Vec<String> {
    vec!["cmd.exe".into(), "/d".into()]
}

/// A command line printing the marker with `suffix`.
#[cfg(unix)]
fn print_mark(suffix: &str) -> Vec<u8> {
    format!("echo \"${MARK_VAR}-{suffix}\"\r").into_bytes()
}

#[cfg(windows)]
fn print_mark(suffix: &str) -> Vec<u8> {
    format!("echo %{MARK_VAR}%-{suffix}\r").into_bytes()
}

/// A command line printing the marker with `suffix` [`LATE_DELAY_SECS`]
/// from now.
#[cfg(unix)]
fn print_mark_later(suffix: &str) -> Vec<u8> {
    format!("sleep {LATE_DELAY_SECS}; echo \"${MARK_VAR}-{suffix}\"\r").into_bytes()
}

/// `ping -n N` waits N - 1 seconds; `timeout` needs console input cmd may
/// not have.
#[cfg(windows)]
fn print_mark_later(suffix: &str) -> Vec<u8> {
    let pings = LATE_DELAY_SECS + 1;
    format!("ping -n {pings} 127.0.0.1 >nul & echo %{MARK_VAR}%-{suffix}\r").into_bytes()
}

/// A `pipe-pane` command that writes output from stdin into `log_path` and
/// exits as soon as `needle` arrives.
#[cfg(unix)]
fn pipe_until_marker(log_path: &Path, needle: &str) -> Vec<String> {
    let script = "while IFS= read -r line; do \
         printf '%s\\n' \"$line\" >> \"$1\"; \
         case \"$line\" in *\"$2\"*) exit 0;; esac; \
         done"
        .to_owned();
    vec![
        "/bin/sh".into(),
        "-c".into(),
        script,
        "_".into(),
        log_path.to_string_lossy().into_owned(),
        needle.to_owned(),
    ]
}

#[cfg(windows)]
fn pipe_until_marker(log_path: &Path, needle: &str) -> Vec<String> {
    let log = log_path.to_string_lossy().replace('\'', "''");
    let needle = needle.replace('\'', "''");
    let ps = format!(
        "$in = [Console]::OpenStandardInput(); \
         $out = [IO.File]::Create('{log}'); \
         $n = '{needle}'; \
         $buf = New-Object byte[] 4096; \
         $acc = ''; \
         try {{ \
           while (($r = $in.Read($buf, 0, $buf.Length)) -gt 0) {{ \
             $out.Write($buf, 0, $r); \
             $out.Flush(); \
             $acc += [Text.Encoding]::UTF8.GetString($buf, 0, $r); \
             if ($acc.Contains($n)) {{ $out.Close(); exit 0 }} \
           }} \
         }} finally {{ \
           $out.Dispose() \
         }}"
    );
    vec![
        "powershell.exe".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        ps,
    ]
}

/// A unique endpoint: a socket in `dir` on Unix, a pipe named by this
/// process and a count on Windows.
fn endpoint(dir: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        dir.join("holder")
    }
    #[cfg(windows)]
    {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let _ = dir;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        PathBuf::from(format!(
            r"\\.\pipe\tmxr-test-holder-{}-{n}",
            std::process::id()
        ))
    }
}

/// A marker unique to this test.
fn mark() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("tmxr-poc-{}-{n}", std::process::id())
}

/// A started holder. Kills it if the test runs past [`TEST_LIMIT`], and
/// when the test ends, so a failure leaves nothing running.
struct Watchdog {
    dir: tempfile::TempDir,
    endpoint: Endpoint,
    holder: Arc<Mutex<Child>>,
    done: Sender<()>,
}

impl Watchdog {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = endpoint(dir.path());
        let endpoint = Endpoint::resolve(Some(&path), None).unwrap();
        let holder = tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
            .arg("__holder")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let holder = Arc::new(Mutex::new(holder));
        let (done, finished) = channel::<()>();
        let watched = Arc::clone(&holder);
        std::thread::spawn(move || {
            if finished.recv_timeout(TEST_LIMIT).is_err() {
                eprintln!("timed out: killing the holder");
                let _ = watched.lock().unwrap().kill();
            }
        });
        Self {
            dir,
            endpoint,
            holder,
            done,
        }
    }

    /// Wait for the holder to exit by itself.
    fn wait_exit(&self) -> std::process::ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.holder.lock().unwrap().try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the holder did not exit");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let _ = self.done.send(());
        let mut holder = self.holder.lock().unwrap_or_else(|e| e.into_inner());
        let _ = holder.kill();
        let _ = holder.wait();
    }
}

/// Fields returned by [`FromHolder::Hello`].
#[derive(Debug, Clone)]
struct HelloInfo {
    version: u16,
    pid: Option<u32>,
    spawn_id: u64,
    pane_id: u32,
    ring_oldest: u64,
    ring_next: u64,
    modes: Option<(u64, ModesRecord)>,
    piping: bool,
}

/// A connection to the holder.
struct Conn {
    stream: Stream,
    /// Output received, and the number its first byte has.
    start: u64,
    output: Vec<u8>,
}

impl Conn {
    /// Connect, retrying while the holder starts listening.
    fn open(holder: &Watchdog) -> Self {
        let deadline = Instant::now() + WAIT;
        let stream = loop {
            match holder.endpoint.connect() {
                Ok(s) => break s,
                Err(e) => {
                    assert!(Instant::now() < deadline, "could not connect: {e}");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };
        Self {
            stream,
            start: 0,
            output: Vec::new(),
        }
    }

    fn send(&mut self, msg: &ToHolder) {
        write_holder_msg(&mut self.stream, msg).unwrap();
    }

    /// Perform the `Hello` handshake with `orphan_timeout_ms`.
    fn hello(&mut self, orphan_timeout_ms: Option<u64>) -> HelloInfo {
        self.send(&ToHolder::Hello {
            version: HOLDER_PROTOCOL_VERSION,
            caps: HolderCaps::NONE,
            token: TEST_TOKEN,
            orphan_timeout_ms,
        });
        let info = self.recv_hello();
        assert_eq!(info.version, HOLDER_PROTOCOL_VERSION);
        info
    }

    /// Start `argv` with the marker variable set to `mark` and the prompt
    /// set to [`PROMPT`], returning the post-spawn `Hello` state.
    fn spawn(&mut self, argv: Vec<String>, mark: &str, spawn_id: u64, pane_id: u32) -> HelloInfo {
        self.send(&ToHolder::Spawn(SpawnRequest {
            argv,
            cwd: None,
            env: vec![
                (MARK_VAR.into(), mark.into()),
                ("PS1".into(), format!("{PROMPT} ")),
                ("PROMPT".into(), PROMPT.replace('>', "$G")),
            ],
            unset_env: Vec::new(),
            cols: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
            login_shell: false,
            spawn_id,
            pane_id,
        }));
        self.recv_hello()
    }

    /// The next message. A hung holder is killed by the [`Watchdog`], which
    /// ends this read.
    fn recv(&mut self) -> FromHolder {
        match read_holder_msg(&mut self.stream)
            .unwrap()
            .expect("the holder hung up")
        {
            FromHolder::Error(e) => panic!("the holder failed: {e}"),
            msg => msg,
        }
    }

    /// Receive a [`FromHolder::Hello`], keeping any interleaved output.
    fn recv_hello(&mut self) -> HelloInfo {
        loop {
            let msg = self.recv();
            match self.keep(msg) {
                None => {}
                Some(FromHolder::Hello {
                    version,
                    pid,
                    spawn_id,
                    pane_id,
                    ring_oldest,
                    ring_next,
                    modes,
                    piping,
                    ..
                }) => {
                    return HelloInfo {
                        version,
                        pid,
                        spawn_id,
                        pane_id,
                        ring_oldest,
                        ring_next,
                        modes,
                        piping,
                    };
                }
                Some(other) => panic!("expected Hello, got {other:?}"),
            }
        }
    }

    /// Take output from `seq`, returning `(oldest, next)` from
    /// [`FromHolder::TakeFromReply`].
    fn take_from(&mut self, seq: u64) -> (u64, u64) {
        self.send(&ToHolder::TakeFrom { seq });
        match self.recv() {
            FromHolder::TakeFromReply { oldest, next } => {
                self.start = seq.clamp(oldest, next);
                self.output.clear();
                (oldest, next)
            }
            other => panic!("expected TakeFromReply, got {other:?}"),
        }
    }

    /// Next expected output sequence number.
    fn next_seq(&self) -> u64 {
        self.start + self.output.len() as u64
    }

    /// Keep an output message, checking it follows on from the last; any
    /// other message is returned.
    fn keep(&mut self, msg: FromHolder) -> Option<FromHolder> {
        match msg {
            FromHolder::Output { seq, bytes } => {
                assert_eq!(seq, self.next_seq(), "output out of sequence");
                self.output.extend(bytes);
                None
            }
            other => Some(other),
        }
    }

    /// Read output until `until` holds of it.
    fn read_until(&mut self, what: &str, until: impl Fn(&[u8]) -> bool) {
        while !until(&self.output) {
            let msg = self.recv();
            if let Some(other) = self.keep(msg) {
                panic!(
                    "expected output, waiting for {what}, got {other:?}; so far: {:?}",
                    String::from_utf8_lossy(&self.output)
                );
            }
        }
    }

    fn read_until_text(&mut self, text: &str) {
        self.read_until(text, |out| find(out, text).is_some());
    }

    /// Read output until the program's exit: its code and signal.
    fn read_exit(&mut self) -> (Option<u32>, Option<i32>) {
        loop {
            let msg = self.recv();
            match self.keep(msg) {
                None | Some(FromHolder::Eof) => {}
                Some(FromHolder::Exited { code, signal }) => return (code, signal),
                Some(other) => panic!("expected output, Eof or Exited, got {other:?}"),
            }
        }
    }

    /// Read output until the active pipe child exits.
    fn read_until_pipe_ended(&mut self) {
        loop {
            let msg = self.recv();
            match self.keep(msg) {
                None => {}
                Some(FromHolder::PipeEnded) => return,
                Some(other) => panic!("expected output or PipeEnded, got {other:?}"),
            }
        }
    }

    /// Drain `FromHolder::Output` while acknowledging each chunk until `needle`
    /// appears either in the raw byte stream or on a 24x80 terminal screen
    /// (ConPTY's VT renderer can insert CSI sequences into marker text after a
    /// heavy output flood).
    fn drain_with_ack_until(&mut self, needle: &str, context: &str) {
        let mut emu = tmxr_term::Emulator::new(24, 80, 0);
        if !self.output.is_empty() {
            let _ = emu.process(&self.output);
        }
        while find(&self.output, needle).is_none() && !emu.screen().contents().contains(needle) {
            let prev_len = self.output.len();
            let msg = self.recv();
            if let Some(other) = self.keep(msg) {
                panic!("expected output while {context}, got {other:?}");
            }
            if self.output.len() > prev_len {
                let _ = emu.process(&self.output[prev_len..]);
            }
            let ack = self.next_seq();
            self.send(&ToHolder::Ack { seq: ack });
        }
    }
}

fn find(haystack: &[u8], needle: &str) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())
}

/// Whether process `pid` is still running.
#[cfg(unix)]
fn running(pid: u32) -> bool {
    let pid = libc::pid_t::try_from(pid).unwrap();
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Whether process `pid` is still running: it can be opened and has no exit
/// code yet.
#[cfg(windows)]
fn running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle,
        STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess,
        OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: OpenProcess takes no pointers; the handle is checked and
    // closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = 0u32;
    // SAFETY: `handle` is a live process handle and `code` a live u32, the
    // only memory the call writes.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
    // SAFETY: `handle` is owned here and closed exactly once.
    unsafe { CloseHandle(handle) };
    ok && i32::try_from(code).is_ok_and(|c| c == STILL_ACTIVE)
}

/// Close the holder on `conn`, then check it exits and `pid` has gone.
fn close(holder: &Watchdog, conn: &mut Conn, pid: u32) {
    conn.send(&ToHolder::Close);
    let status = holder.wait_exit();
    assert!(status.success(), "the holder exited with {status}");
    let deadline = Instant::now() + WAIT;
    while running(pid) {
        assert!(Instant::now() < deadline, "the program {pid} still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_holder_keeps_its_program_across_connections() {
    let holder = Watchdog::start();
    let mark = mark();
    let one = format!("{mark}-one");
    let late = format!("{mark}-late");
    let two = format!("{mark}-two");

    // The first server: starts the program, sees its output, and goes.
    let mut first = Conn::open(&holder);
    let initial = first.hello(None);
    assert!(initial.pid.is_none());
    let spawned = first.spawn(shell(), &mark, 1, 1);
    let pid = spawned.pid.expect("a pid");
    assert_eq!((spawned.ring_oldest, spawned.ring_next), (0, 0));
    assert_eq!((spawned.spawn_id, spawned.pane_id), (1, 1));
    assert_eq!(first.take_from(0).0, 0);
    first.read_until_text(PROMPT);
    first.send(&ToHolder::Input(print_mark("one")));
    first.read_until_text(&one);
    first.send(&ToHolder::Input(print_mark_later("late")));
    let seen = first.output.clone();
    drop(first);

    // Nothing connected while the late line is printed.
    std::thread::sleep(DISCONNECTED);

    // The second server: the same program, all its output from the start.
    let mut second = Conn::open(&holder);
    let reconnected = second.hello(None);
    assert_eq!(reconnected.pid, Some(pid), "a different program");
    assert_eq!(reconnected.ring_oldest, 0);
    assert!(
        reconnected.ring_next >= seen.len() as u64,
        "{} < {}",
        reconnected.ring_next,
        seen.len()
    );
    let (oldest, next) = second.take_from(0);
    assert_eq!(oldest, 0);
    let kept = usize::try_from(next).unwrap();
    second.read_until("the ring", |out| out.len() >= kept);
    assert_eq!(
        &second.output[..seen.len()],
        &seen[..],
        "the replay differs from what the first connection saw"
    );
    let replay = String::from_utf8_lossy(&second.output[..kept]).into_owned();
    let (at_one, at_late) = (replay.find(&one), replay.find(&late));
    assert!(
        at_one.is_some() && at_late.is_some() && at_one < at_late,
        "the ring lacks {one} then {late}: {replay:?}"
    );
    second.send(&ToHolder::Resize {
        cols: 100,
        rows: 30,
        pixel_width: 1000,
        pixel_height: 600,
    });
    second.send(&ToHolder::Input(print_mark("two")));
    second.read_until_text(&two);
    assert!(find(&second.output, &late) < find(&second.output, &two));
    // ConPTY's startup query, if it sent one, did not reach the server.
    #[cfg(windows)]
    assert!(
        find(&second.output, "\x1b[6n").is_none(),
        "the startup query reached the server: {:?}",
        String::from_utf8_lossy(&second.output)
    );

    close(&holder, &mut second, pid);
}

/// A command that prints the marker with `-first` and `-tail`, `delay`
/// seconds from now, then exits with status 3.
#[cfg(unix)]
fn print_and_exit(delay: u64) -> Vec<String> {
    vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        format!("sleep {delay}; echo \"${MARK_VAR}-first\"; echo \"${MARK_VAR}-tail\"; exit 3"),
    ]
}

#[cfg(windows)]
fn print_and_exit(delay: u64) -> Vec<String> {
    let pings = delay + 1;
    vec![
        "cmd.exe".to_owned(),
        "/d".to_owned(),
        "/c".to_owned(),
        format!(
            "ping -n {pings} 127.0.0.1 >nul & echo %{MARK_VAR}%-first& echo %{MARK_VAR}%-tail& exit /b 3"
        ),
    ]
}

/// Run [`print_and_exit`] and take its output, either while it runs or
/// only once it has gone: its exit must be reported after all its output,
/// and the holder must then exit cleanly on `Close`.
fn exit_is_reported_after_the_last_output(while_running: bool) {
    let holder = Watchdog::start();
    let mark = mark();
    let mut conn = Conn::open(&holder);
    conn.hello(None);
    let spawned = conn.spawn(
        print_and_exit(if while_running { LATE_DELAY_SECS } else { 0 }),
        &mark,
        1,
        1,
    );
    let pid = spawned.pid.expect("a pid");
    if !while_running {
        let deadline = Instant::now() + WAIT;
        while running(pid) {
            assert!(Instant::now() < deadline, "the program {pid} still runs");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    conn.take_from(0);
    let (code, signal) = conn.read_exit();
    let text = String::from_utf8_lossy(&conn.output).into_owned();
    assert!(
        text.contains(&format!("{mark}-first")) && text.contains(&format!("{mark}-tail")),
        "the output before Exited is not all there: {text:?}"
    );
    assert_eq!((code, signal), (Some(3), None));
    close(&holder, &mut conn, pid);
}

#[test]
fn an_exit_is_reported_after_the_last_output() {
    exit_is_reported_after_the_last_output(true);
}

#[test]
fn an_exit_before_any_connection_takes_output_is_reported_after_it() {
    exit_is_reported_after_the_last_output(false);
}

/// How long the left-behind child below waits before writing: well under
/// the holder's `EXIT_DRAIN`.
#[cfg(target_os = "linux")]
const TAIL_DELAY: Duration = Duration::from_millis(300);

/// A child that ignores SIGHUP outlives the program on Linux and writes
/// after the program's exit; that output must come before `Exited`.
#[cfg(target_os = "linux")]
#[test]
fn a_child_ignoring_hangups_writes_before_the_exit_is_reported() {
    let holder = Watchdog::start();
    let mark = mark();
    let delay = TAIL_DELAY.as_secs_f64();
    let argv = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        format!(
            "trap '' HUP; (sleep {delay}; echo \"${MARK_VAR}-tail\") & echo \"${MARK_VAR}-first\"; exit 3"
        ),
    ];
    let mut conn = Conn::open(&holder);
    conn.hello(None);
    let spawned = conn.spawn(argv, &mark, 1, 1);
    let pid = spawned.pid.expect("a pid");
    conn.take_from(0);
    let (code, signal) = conn.read_exit();
    let text = String::from_utf8_lossy(&conn.output).into_owned();
    assert!(
        text.contains(&format!("{mark}-first")) && text.contains(&format!("{mark}-tail")),
        "the child's late output is not before Exited: {text:?}"
    );
    assert_eq!((code, signal), (Some(3), None));
    close(&holder, &mut conn, pid);
}

/// `Close` ends a program that ignores the hangup it is sent first.
#[cfg(unix)]
#[test]
fn close_kills_a_program_that_ignores_hangups() {
    let holder = Watchdog::start();
    let mark = mark();
    let argv = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        format!("trap '' HUP; echo \"${MARK_VAR}-ready\"; while :; do sleep 1; done"),
    ];
    let mut conn = Conn::open(&holder);
    conn.hello(None);
    let spawned = conn.spawn(argv, &mark, 1, 1);
    let pid = spawned.pid.expect("a pid");
    conn.take_from(0);
    conn.read_until_text(&format!("{mark}-ready"));
    close(&holder, &mut conn, pid);
}

/// A `Modes` record sent by the server persists across disconnect and
/// reconnect in `FromHolder::Hello.modes`.
#[test]
fn modes_record_persists_across_reconnect() {
    let holder = Watchdog::start();
    let mark = mark();
    let record = ModesRecord {
        bracketed_paste: true,
        app_cursor: true,
        app_keypad: false,
        focus_events: true,
        mouse_mode: 2,
        mouse_encoding: 1,
        alternate_screen: true,
        modify_other_keys: 2,
        kitty_flags_main: vec![1, 5],
        kitty_flags_alt: vec![3],
    };

    let mut first = Conn::open(&holder);
    first.hello(None);
    let spawned = first.spawn(shell(), &mark, 1, 5);
    let pid = spawned.pid.expect("a pid");
    first.take_from(0);
    first.read_until_text(PROMPT);
    let seq = first.next_seq();
    first.send(&ToHolder::Modes {
        seq,
        record: record.clone(),
    });
    // Round-trip a Hello so the holder has processed Modes before disconnect.
    let ack = first.hello(None);
    assert_eq!(ack.modes, Some((seq, record.clone())));
    drop(first);

    let mut second = Conn::open(&holder);
    let reconnected = second.hello(None);
    assert_eq!(reconnected.pid, Some(pid));
    assert_eq!(reconnected.modes, Some((seq, record)));
    close(&holder, &mut second, pid);
}

/// `respawn-pane`: after a program exits, a second `Spawn` starts a new
/// program in the same holder with updated `pid` and `spawn_id`.
#[test]
fn respawn_in_the_same_holder_after_exit() {
    let holder = Watchdog::start();
    let mark_one = mark();
    let mark_two = mark();

    let mut conn = Conn::open(&holder);
    conn.hello(None);
    let first = conn.spawn(print_and_exit(0), &mark_one, 1, 7);
    assert_eq!((first.spawn_id, first.pane_id), (1, 7));
    conn.take_from(0);
    let (code, signal) = conn.read_exit();
    assert_eq!((code, signal), (Some(3), None));
    assert!(
        String::from_utf8_lossy(&conn.output).contains(&format!("{mark_one}-tail")),
        "first program output missing"
    );

    // Respawn in the same holder.
    let second = conn.spawn(print_and_exit(0), &mark_two, 2, 7);
    let pid2 = second.pid.expect("second pid");
    assert_eq!((second.spawn_id, second.pane_id), (2, 7));
    let (code2, signal2) = conn.read_exit();
    assert_eq!((code2, signal2), (Some(3), None));
    assert!(
        String::from_utf8_lossy(&conn.output).contains(&format!("{mark_two}-tail")),
        "second program output missing"
    );

    close(&holder, &mut conn, pid2);
}

/// `Going` pauses the orphan timeout while disconnected and retains output
/// from `snapshot_seq` onwards for the reconnecting server.
#[test]
fn going_state_preserved_across_reconnect() {
    let holder = Watchdog::start();
    let mark = mark();
    let before = format!("{mark}-before");
    let after = format!("{mark}-after");

    let mut first = Conn::open(&holder);
    // Short orphan timeout: without `Going`, disconnecting for 2s would kill
    // the holder.
    first.hello(Some(300));
    let spawned = first.spawn(shell(), &mark, 1, 9);
    let pid = spawned.pid.expect("a pid");
    first.take_from(0);
    first.read_until_text(PROMPT);
    first.send(&ToHolder::Input(print_mark("before")));
    first.read_until_text(&before);
    let snapshot_seq = first.next_seq();
    first.send(&ToHolder::Input(print_mark_later("after")));
    first.send(&ToHolder::Going { snapshot_seq });
    // Ensure `Going` is processed before closing the connection.
    let _ = first.hello(Some(300));
    drop(first);

    // Stay disconnected well past the 300ms orphan timeout and LATE_DELAY_SECS.
    std::thread::sleep(Duration::from_secs(LATE_DELAY_SECS + 1));

    let mut second = Conn::open(&holder);
    let reconnected = second.hello(None);
    assert_eq!(reconnected.pid, Some(pid));
    assert!(
        reconnected.ring_oldest <= snapshot_seq,
        "ring evicted past snapshot_seq: {} > {snapshot_seq}",
        reconnected.ring_oldest
    );
    let (oldest, _next) = second.take_from(snapshot_seq);
    assert!(oldest <= snapshot_seq);
    second.read_until_text(&after);
    close(&holder, &mut second, pid);
}

/// `Pipe` captures raw pane output into the pipe child and reports
/// `FromHolder::PipeEnded` when the child exits.
#[test]
fn pipe_captures_raw_output_and_reports_pipe_ended() {
    let holder = Watchdog::start();
    let mark = mark();
    let piped = format!("{mark}-piped");
    let log_path = holder.dir.path().join("pipe.log");

    let mut conn = Conn::open(&holder);
    conn.hello(None);
    let spawned = conn.spawn(shell(), &mark, 1, 11);
    let pid = spawned.pid.expect("a pid");
    conn.take_from(0);
    conn.read_until_text(PROMPT);

    conn.send(&ToHolder::Pipe(PipeRequest {
        argv: pipe_until_marker(&log_path, &piped),
        cwd: None,
        env: Vec::new(),
        out: true,
        input: false,
    }));
    // Confirm the holder reports `piping: true` once Pipe is processed.
    let mid = conn.hello(None);
    assert!(mid.piping, "expected piping=true after Pipe");

    conn.send(&ToHolder::Input(print_mark("piped")));
    conn.read_until_pipe_ended();

    let logged = std::fs::read_to_string(&log_path).expect("pipe log written");
    assert!(
        logged.contains(&piped),
        "pipe log did not capture {piped:?}: {logged:?}"
    );
    let after = conn.hello(None);
    assert!(!after.piping, "expected piping=false after PipeEnded");

    close(&holder, &mut conn, pid);
}

/// Connections with a mismatched token or sending messages before `Hello` are
/// refused with `FromHolder::Error` without disrupting the authenticated owner.
#[test]
fn mismatched_token_is_refused_without_disrupting_owner() {
    let holder = Watchdog::start();
    let mark = mark();
    let alive = format!("{mark}-alive");

    let mut owner = Conn::open(&holder);
    owner.hello(None);
    let spawned = owner.spawn(shell(), &mark, 1, 13);
    let pid = spawned.pid.expect("a pid");
    owner.take_from(0);
    owner.read_until_text(PROMPT);

    // Mismatched token in Hello is refused with FromHolder::Error.
    let mut bad_token = Conn::open(&holder);
    bad_token.send(&ToHolder::Hello {
        version: HOLDER_PROTOCOL_VERSION,
        caps: HolderCaps::NONE,
        token: [0xff; 16],
        orphan_timeout_ms: None,
    });
    match read_holder_msg::<_, FromHolder>(&mut bad_token.stream)
        .unwrap()
        .expect("expected error reply")
    {
        FromHolder::Error(msg) => assert!(msg.contains("token"), "unexpected error: {msg}"),
        other => panic!("expected FromHolder::Error, got {other:?}"),
    }
    drop(bad_token);

    // Non-Hello message before authentication is refused with FromHolder::Error.
    let mut unauthed = Conn::open(&holder);
    unauthed.send(&ToHolder::Close);
    match read_holder_msg::<_, FromHolder>(&mut unauthed.stream)
        .unwrap()
        .expect("expected error reply")
    {
        FromHolder::Error(msg) => assert!(msg.contains("Hello"), "unexpected error: {msg}"),
        other => panic!("expected FromHolder::Error, got {other:?}"),
    }
    drop(unauthed);

    // The authenticated owner connection is still active and unaffected.
    owner.send(&ToHolder::Input(print_mark("alive")));
    owner.read_until_text(&alive);
    close(&holder, &mut owner, pid);
}

/// Command that writes more than 1 MiB (the holder's output ring capacity)
/// followed by a marker line.
#[cfg(unix)]
fn write_over_ring_cmd(marker: &str) -> Vec<String> {
    let script = format!(
        "i=0; \
         line='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'; \
         line=\"$line$line$line$line$line$line$line$line\"; \
         line=\"$line$line$line$line$line$line$line$line\"; \
         while [ $i -lt 320 ]; do printf '%s\\n' \"$line\"; i=$((i+1)); done; \
         printf '%s\\n' '{marker}'; \
         exec sleep 30"
    );
    vec!["/bin/sh".into(), "-c".into(), script]
}

#[cfg(windows)]
fn write_over_ring_cmd(marker: &str) -> Vec<String> {
    let ps = format!(
        "$s = '0123456789abcdef' * 256; \
         for ($i = 0; $i -lt 320; $i++) {{ [Console]::Out.WriteLine($s) }}; \
         [Console]::Out.WriteLine(); \
         [Console]::Out.WriteLine('{marker}'); \
         Start-Sleep -Seconds 30"
    );
    vec![
        "powershell.exe".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        ps,
    ]
}

/// Shell command line (typed into an interactive shell) that writes more than
/// 1 MiB followed by `${MARK_VAR}-{suffix}`, constructed dynamically so the
/// echoed command line never matches the output marker.
#[cfg(unix)]
fn write_over_ring_input(suffix: &str) -> Vec<u8> {
    format!(
        "i=0; \
         line='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'; \
         line=\"$line$line$line$line$line$line$line$line\"; \
         line=\"$line$line$line$line$line$line$line$line\"; \
         while [ $i -lt 320 ]; do printf '%s\\n' \"$line\"; i=$((i+1)); done; \
         printf '%s-%s\\n' \"${MARK_VAR}\" '{suffix}'\r"
    )
    .into_bytes()
}

#[cfg(windows)]
fn write_over_ring_input(suffix: &str) -> Vec<u8> {
    format!(
        "powershell.exe -NoProfile -NonInteractive -Command \
         \"$s = '0123456789abcdef' * 256; \
         for ($i = 0; $i -lt 320; $i++) {{ [Console]::Out.WriteLine($s) }}; \
         [Console]::Out.WriteLine(); \
         [Console]::Out.WriteLine($env:{MARK_VAR} + '-{suffix}')\"\r"
    )
    .into_bytes()
}

/// Without `Going`, output exceeding the 1 MiB ring evicts the oldest bytes
/// and `TakeFrom { seq: 0 }` reports `oldest > 0` (the gap) while streaming
/// contiguous bytes up to `next`.
#[test]
fn ring_overflow_without_going_reports_gap_on_take_from() {
    let holder = Watchdog::start();
    let mark = mark();
    let done = format!("{mark}-overflow-done");

    let mut first = Conn::open(&holder);
    first.hello(None);
    let spawned = first.spawn(write_over_ring_cmd(&done), &mark, 1, 20);
    let pid = spawned.pid.expect("a pid");
    // Disconnect immediately so flow control does not pause the PTY reader
    // and the ring overflows freely.
    drop(first);

    let deadline = Instant::now() + WAIT;
    let mut second = loop {
        std::thread::sleep(Duration::from_millis(50));
        let mut conn = Conn::open(&holder);
        let info = conn.hello(None);
        if info.ring_oldest > 0 {
            break conn;
        }
        assert!(
            Instant::now() < deadline,
            "ring did not overflow (ring_oldest={}, ring_next={})",
            info.ring_oldest,
            info.ring_next
        );
    };

    let (oldest, next) = second.take_from(0);
    assert!(
        oldest > 0,
        "expected TakeFrom to report gap: oldest={oldest}"
    );
    assert!(oldest <= next, "expected oldest <= next: {oldest} > {next}");
    assert!(
        next - oldest <= tmxr_proto::holder::DEFAULT_RING_CAPACITY as u64,
        "retained span {} exceeds ring capacity",
        next - oldest
    );
    // Keep acknowledging while reading so connected flow control stays open.
    second.drain_with_ack_until(&done, "draining overflow");

    close(&holder, &mut second, pid);
}

/// With `Going { snapshot_seq }`, the holder pauses the PTY reader instead of
/// evicting bytes at or after `snapshot_seq`, so reconnecting and calling
/// `TakeFrom { seq: snapshot_seq }` sees `oldest <= snapshot_seq` and receives
/// all output once resumed.
#[test]
fn ring_overflow_with_going_retains_from_snapshot_seq() {
    let holder = Watchdog::start();
    let mark = mark();
    let done = format!("{mark}-going-done");

    let mut first = Conn::open(&holder);
    first.hello(None);
    let spawned = first.spawn(shell(), &mark, 1, 21);
    let pid = spawned.pid.expect("a pid");
    first.take_from(0);
    first.read_until_text(PROMPT);

    let snapshot_seq = first.next_seq();
    first.send(&ToHolder::Going { snapshot_seq });
    // Ensure Going is processed before flooding output and disconnecting.
    let _ = first.hello(None);
    first.send(&ToHolder::Input(write_over_ring_input("going-done")));
    drop(first);

    // Wait until the ring fills to the Going backpressure threshold.
    let cap = tmxr_proto::holder::DEFAULT_RING_CAPACITY as u64;
    let deadline = Instant::now() + WAIT;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let mut probe = Conn::open(&holder);
        let info = probe.hello(None);
        assert!(
            info.ring_oldest <= snapshot_seq,
            "Going evicted past snapshot_seq: {} > {snapshot_seq}",
            info.ring_oldest
        );
        if info.ring_next.saturating_sub(snapshot_seq) >= cap {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "ring did not reach Going pause threshold (ring_next={}, snapshot_seq={snapshot_seq})",
            info.ring_next
        );
    }

    let mut second = Conn::open(&holder);
    let reconnected = second.hello(None);
    assert_eq!(reconnected.pid, Some(pid));
    assert!(
        reconnected.ring_oldest <= snapshot_seq,
        "ring evicted past snapshot_seq: {} > {snapshot_seq}",
        reconnected.ring_oldest
    );
    let (oldest, _next) = second.take_from(snapshot_seq);
    assert!(
        oldest <= snapshot_seq,
        "TakeFrom reported eviction past snapshot_seq: {oldest} > {snapshot_seq}"
    );
    second.drain_with_ack_until(&done, "draining Going replay");

    close(&holder, &mut second, pid);
}
