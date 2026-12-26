//! End-to-end: the real `tmxr` binary in a real pseudo-terminal (a ConPTY on
//! Windows), driven with keystrokes and checked by what its screen shows.
//!
//! Every test gets its own socket label, socket directory and XDG roots, so
//! nothing touches a running server or the user's config and saved sessions.
//! The harness is here; the tests are in the modules below, by area.

mod buffers_and_shell;
mod connect;
mod copy_mode;
mod input;
mod keyboard;
mod kitty_keys;
mod overlays;
mod panes;
mod resurrect;
mod sessions;
mod status_and_options;
mod windows;

use std::io::{
    Read,
    Write,
};
use std::path::{
    Path,
    PathBuf,
};
use std::sync::{
    Arc,
    Mutex,
};
use std::time::{
    Duration,
    Instant,
};

use portable_pty::{
    CommandBuilder,
    PtySize,
    native_pty_system,
};
use tmxr_term::Emulator;

const COLS: u16 = 100;
const ROWS: u16 = 30;
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long a terminal's output stays unchanged before [`Screen::wait_exit`]
/// takes everything an exited client wrote as read.
const OUTPUT_SETTLED: Duration = Duration::from_millis(200);
/// Longer than the server's `mouse::CLICK_TIME` (tmux's
/// `KEYC_CLICK_TIMEOUT`): a press this long after the last on the same pane
/// is a click of its own, not the second of a double click.
const PAST_CLICK_TIME: Duration = Duration::from_millis(500);

struct Tmxr {
    dir: tempfile::TempDir,
    label: String,
    config: PathBuf,
}

/// A UTF-8 locale every platform the tests run on has: macOS ships no
/// `C.UTF-8`, Linux no `en_US.UTF-8` on every machine. Windows itself reads
/// none of the locale variables, but `glyphs auto` does, and takes
/// `C.UTF-8` as Unicode.
const UTF8_LOCALE: &str = if cfg!(target_os = "macos") {
    "en_US.UTF-8"
} else {
    "C.UTF-8"
};

impl Tmxr {
    fn new(name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let label = format!("e2e-{name}-{}", std::process::id());
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let config = dir.path().join("config.toml");
        // No clipboard: copying in a test must not overwrite the desktop's.
        // No assume-paste-time: a test types a whole key sequence in one
        // write, which tmux's would take as pasted text. The shell as the
        // default command, so a pane's shell is not a login shell: a login
        // shell reads the machine's profile, which on macOS reorders PATH
        // (`path_helper`) and sets a longer prompt.
        let pane_holders = if std::env::var_os("TMXR_E2E_PANE_HOLDERS").is_some_and(|v| v == "1") {
            "pane-holders = true\n"
        } else {
            ""
        };
        std::fs::write(
            &config,
            format!("{pane_holders}default-shell = {shell:?}\ndefault-command = {shell:?}\nset-clipboard = \"off\"\nassume-paste-time = 0\n[resurrect]\nrestore-on-start = false\nauto-save-minutes = 0\n"),
        )
        .unwrap();
        Self { dir, label, config }
    }

    /// Enable `pane-holders = true` with `pane-holder-timeout = timeout_secs`
    /// in the test config without duplicating keys if already present.
    fn enable_pane_holders(&self, timeout_secs: u64) {
        let base = std::fs::read_to_string(&self.config).unwrap();
        let filtered: String = base
            .lines()
            .filter(|l| {
                !matches!(
                    l.split_once('=').map(|(k, _)| k.trim()),
                    Some("pane-holders" | "pane-holder-timeout")
                )
            })
            .map(|l| format!("{l}\n"))
            .collect();
        std::fs::write(
            &self.config,
            format!("pane-holders = true\npane-holder-timeout = {timeout_secs}\n{filtered}"),
        )
        .unwrap();
    }

    fn env(&self) -> Vec<(String, String)> {
        let d = self.dir.path();
        let mut env = vec![
            (
                "TMXR_TMPDIR".to_owned(),
                d.join("sock").display().to_string(),
            ),
            ("TERM".to_owned(), "xterm-256color".to_owned()),
            // A terminal that says it takes 24-bit colour, as most do, so
            // `rgb-colour auto` sends the theme as it is whatever ran the
            // tests. A test of another terminal unsets it in `vars`.
            ("COLORTERM".to_owned(), "truecolor".to_owned()),
            ("TMXR".to_owned(), String::new()),
            // A UTF-8 locale, whatever ran the tests: the server inherits it
            // from the client that starts it and the panes from the server,
            // and a shell without one (macOS's bash 3.2) drops what it is
            // typed beyond ASCII. `glyphs auto` reads it as Unicode. A test
            // of another locale, or none, sets or removes it in `vars`.
            ("LANG".to_owned(), UTF8_LOCALE.to_owned()),
            // These two win over `LANG`, so the host's must not leak in: an
            // empty one is unset, to the C library and to `glyphs auto`.
            ("LC_ALL".to_owned(), String::new()),
            ("LC_CTYPE".to_owned(), String::new()),
            // Over SSH tmxr leaves the desktop's clipboard alone
            // (`clipboard::Local::copy`): a test that copies must not
            // overwrite it.
            ("SSH_CONNECTION".to_owned(), String::new()),
        ];
        for (var, sub) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            env.push((var.to_owned(), d.join(sub).display().to_string()));
        }
        env
    }

    fn args<'a>(&'a self, rest: &[&'a str]) -> Vec<String> {
        let mut a = vec![
            "-L".to_owned(),
            self.label.clone(),
            "-f".to_owned(),
            self.config.display().to_string(),
        ];
        a.extend(rest.iter().map(|s| (*s).to_owned()));
        a
    }

    /// Run a command client.
    fn output(&self, rest: &[&str]) -> std::process::Output {
        tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
            .args(self.args(rest))
            .envs(self.env())
            .output()
            .unwrap()
    }

    /// Run a command client with `input` piped into it.
    fn output_with_stdin(&self, rest: &[&str], input: &[u8]) -> std::process::Output {
        let mut child = tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
            .args(self.args(rest))
            .envs(self.env())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input).unwrap();
        child.wait_with_output().unwrap()
    }

    /// Run a command client against the server at `socket` (`-S`) in place
    /// of the test's label.
    fn output_at(&self, socket: &str, rest: &[&str]) -> std::process::Output {
        tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
            .args(["-S", socket, "-f"])
            .arg(&self.config)
            .args(rest)
            .envs(self.env())
            .output()
            .unwrap()
    }

    /// Run a command client and return its stdout.
    fn run(&self, rest: &[&str]) -> String {
        String::from_utf8_lossy(&self.output(rest).stdout).into_owned()
    }

    /// Wait until a command's output satisfies `pred`.
    fn wait_run(&self, rest: &[&str], what: &str, pred: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let full = self.output(rest);
            let out = String::from_utf8_lossy(&full.stdout).into_owned();
            if pred(&out) {
                return out;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; last output ({}):\n{out}\nstderr:\n{}",
                full.status,
                String::from_utf8_lossy(&full.stderr)
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Wait until `target`'s shell shows its prompt: keys sent to a pane on
    /// Windows before its shell first reads can leave the Enter held in
    /// ConPTY until more input arrives.
    fn wait_prompt(&self, target: &str) {
        self.wait_run(&["capture-pane", "-p", "-t", target], "the prompt", |o| {
            o.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .is_some_and(|l| l.trim_end().ends_with(['>', '$', '#']))
        });
    }

    /// Wait until `target`'s shell has started: its prompt is showing, and
    /// on Windows ConPTY has reported cmd's title, which arrives on its own
    /// time and would otherwise land on what the test does next.
    fn wait_settled(&self, target: &str) {
        self.wait_prompt(target);
        if cfg!(windows) {
            self.wait_run(
                &["display-message", "-p", "-t", target, "#{pane_title}"],
                "the shell's title",
                |o| o.contains("cmd"),
            );
        }
    }

    /// The newest resurrect save's text.
    fn newest_save(&self) -> String {
        let dir = self.dir.path().join("data").join("tmxr").join("resurrect");
        let newest = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .flat_map(|server| std::fs::read_dir(server.path()).unwrap().flatten())
            .map(|f| f.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .max()
            .expect("a save");
        std::fs::read_to_string(newest).unwrap()
    }

    /// Start an attaching client in a pseudo-terminal.
    fn attach(&self, rest: &[&str]) -> Screen {
        self.spawn(env!("CARGO_BIN_EXE_tmxr"), &self.args(rest))
    }

    /// [`Tmxr::attach`] with variables set (`Some`) or removed (`None`) in
    /// the client's environment, over what the test runner has.
    fn attach_env(&self, rest: &[&str], vars: &[(&str, Option<&str>)]) -> Screen {
        self.spawn_env(env!("CARGO_BIN_EXE_tmxr"), &self.args(rest), vars)
    }

    /// [`Tmxr::attach`] run in directory `cwd`.
    fn attach_in(&self, cwd: &Path, rest: &[&str]) -> Screen {
        self.spawn_at(cwd, env!("CARGO_BIN_EXE_tmxr"), &self.args(rest), &[])
    }

    /// Start `program` in a pseudo-terminal with the test's environment.
    fn spawn(&self, program: &str, args: &[String]) -> Screen {
        self.spawn_env(program, args, &[])
    }

    /// [`Tmxr::spawn`] with variables set or removed, as [`Tmxr::attach_env`].
    fn spawn_env(&self, program: &str, args: &[String], vars: &[(&str, Option<&str>)]) -> Screen {
        self.spawn_at(self.dir.path(), program, args, vars)
    }

    /// [`Tmxr::attach`] in a terminal that takes synchronized updates and
    /// tells its colours and color scheme, as foot does: it answers DECRQM
    /// for mode 2026 as set, OSC 10 and 11 with [`TERMINAL_FG`] and
    /// [`TERMINAL_BG`], and `CSI ? 996 n` with [`TERMINAL_THEME`].
    #[cfg(unix)]
    fn attach_sync(&self, rest: &[&str]) -> Screen {
        self.terminal(
            self.dir.path(),
            env!("CARGO_BIN_EXE_tmxr"),
            &self.args(rest),
            &[],
            Answers {
                sync: true,
                ..Answers::default()
            },
        )
    }

    /// [`Tmxr::attach`] in a terminal where `keys` are typed while the
    /// client asks what it speaks: written just ahead of the answer to the
    /// first DA1 query (`CSI c`), which the client asks last.
    #[cfg(unix)]
    fn attach_typing_in_probe(&self, rest: &[&str], keys: &[u8]) -> Screen {
        self.terminal(
            self.dir.path(),
            env!("CARGO_BIN_EXE_tmxr"),
            &self.args(rest),
            &[],
            Answers {
                typed_before_da1: Some(keys.to_vec()),
                ..Answers::default()
            },
        )
    }

    /// [`Tmxr::attach`] in a terminal without the kitty keyboard protocol:
    /// it answers no kitty query (`CSI ? u`), as xterm does not.
    #[cfg(unix)]
    fn attach_legacy(&self, rest: &[&str]) -> Screen {
        self.terminal(
            self.dir.path(),
            env!("CARGO_BIN_EXE_tmxr"),
            &self.args(rest),
            &[],
            Answers {
                kitty: false,
                ..Answers::default()
            },
        )
    }

    /// [`Tmxr::attach`] in a terminal that answers XTVERSION as xterm does,
    /// `XTerm(390)`, which tmux gives modifyOtherKeys; with the kitty
    /// keyboard protocol too where `kitty`, as no xterm has.
    #[cfg(unix)]
    fn attach_xterm(&self, rest: &[&str], kitty: bool) -> Screen {
        self.terminal(
            self.dir.path(),
            env!("CARGO_BIN_EXE_tmxr"),
            &self.args(rest),
            &[],
            Answers {
                kitty,
                version: Some(XTERM_VERSION),
                ..Answers::default()
            },
        )
    }

    /// [`Tmxr::attach`] in a session with no controlling terminal: the pty
    /// is the client's standard streams only, as under a launcher that
    /// calls `setsid` and hands on its terminal (some service managers and
    /// test harnesses). Unix only: a Windows console has no controlling
    /// terminal to lack.
    #[cfg(unix)]
    fn attach_without_controlling_terminal(&self, rest: &[&str]) -> Screen {
        self.terminal(
            self.dir.path(),
            env!("CARGO_BIN_EXE_tmxr"),
            &self.args(rest),
            &[],
            Answers {
                controlling: false,
                ..Answers::default()
            },
        )
    }

    /// [`Tmxr::spawn_env`] in directory `cwd`.
    fn spawn_at(
        &self,
        cwd: &Path,
        program: &str,
        args: &[String],
        vars: &[(&str, Option<&str>)],
    ) -> Screen {
        self.terminal(cwd, program, args, vars, Answers::default())
    }

    /// [`Tmxr::spawn_at`], the terminal answering as `answers` says.
    fn terminal(
        &self,
        cwd: &Path,
        program: &str,
        args: &[String],
        vars: &[(&str, Option<&str>)],
        answers: Answers,
    ) -> Screen {
        let Answers {
            sync,
            kitty,
            version,
            mut typed_before_da1,
            controlling,
        } = answers;
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        for (k, v) in self.env() {
            cmd.env(k, v);
        }
        // Not Windows Terminal, whatever ran the tests: a WT_SESSION passed
        // down turns on win32-input-mode, which this terminal does not
        // speak, so its raw C-Space and Alt keys would not read as keys. A
        // test of Windows Terminal sets it in `vars`.
        cmd.env_remove("WT_SESSION");
        // The colours `rgb-colour auto` gives this terminal are those of
        // `Tmxr::env` (24-bit, by its COLORTERM), whatever ran the tests: a
        // NO_COLOR passed down leaves every colour out, and a TERM_PROGRAM
        // such as vscode's gives 24-bit colour to a test that unsets
        // COLORTERM for the 256. A test of either sets it in `vars`.
        cmd.env_remove("NO_COLOR");
        cmd.env_remove("TERM_PROGRAM");
        for (k, v) in vars {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            }
        }
        cmd.cwd(cwd);
        cmd.set_controlling_tty(controlling);
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let emu = Arc::new(Mutex::new(Emulator::new(ROWS, COLS, 0)));
        let raw = Arc::new(Mutex::new(Vec::new()));
        let paused = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let light = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let emu = Arc::clone(&emu);
            let writer = Arc::clone(&writer);
            let raw = Arc::clone(&raw);
            let paused = Arc::clone(&paused);
            let light = Arc::clone(&light);
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    while paused.load(std::sync::atomic::Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let Ok(n) = reader.read(&mut buf) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let asked = |query: &[u8]| buf[..n].windows(query.len()).any(|w| w == query);
                    if sync && asked(SYNC_QUERY) {
                        let _ = writer.lock().unwrap().write_all(b"\x1b[?2026;2$y");
                    }
                    let (fg, bg) = if light.load(std::sync::atomic::Ordering::Relaxed) {
                        (LIGHT_FG, LIGHT_BG)
                    } else {
                        (TERMINAL_FG, TERMINAL_BG)
                    };
                    for (query, colour) in [
                        (&b"\x1b]10;?"[..], fg),
                        (&b"\x1b]11;?"[..], bg),
                        (&b"\x1b[?996n"[..], TERMINAL_THEME),
                    ] {
                        if sync && asked(query) {
                            let _ = writer.lock().unwrap().write_all(colour);
                        }
                    }
                    if let Some(version) = version.filter(|_| asked(XTVERSION_QUERY)) {
                        let answer = format!("\x1bP>|{version}\x1b\\");
                        let _ = writer.lock().unwrap().write_all(answer.as_bytes());
                    }
                    // DA2 as xterm's, not the emulator's tmux-like 84, which
                    // tmux 3.8 (and the client) take for a terminal with
                    // extended keys.
                    if asked(DA2_QUERY) {
                        let _ = writer.lock().unwrap().write_all(DA2_ANSWER);
                    }
                    if asked(DA1_QUERY)
                        && let Some(keys) = typed_before_da1.take()
                    {
                        let _ = writer.lock().unwrap().write_all(&keys);
                    }
                    // Answer terminal queries (ConPTY's cursor-position
                    // probe, the client's capability probes) like a terminal;
                    // mode 2026's as answered above, which the emulator,
                    // holding a pane's synchronized output, would say it
                    // knows.
                    let mut fed = without(&buf[..n], SYNC_QUERY);
                    if !kitty {
                        fed = without(&fed, KITTY_QUERY);
                    }
                    if version.is_some() {
                        fed = without(&fed, XTVERSION_QUERY);
                    }
                    fed = without(&fed, DA2_QUERY);
                    let replies = emu.lock().unwrap().process(&fed);
                    if !replies.is_empty() {
                        let _ = writer.lock().unwrap().write_all(&replies);
                    }
                    // Logged once answered: a query seen in the log has
                    // its answer written, ahead of anything sent after.
                    raw.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            });
        }
        Screen {
            master: pair.master,
            writer,
            emu,
            raw,
            child,
            paused,
            #[cfg(unix)]
            light,
        }
    }
}

/// How [`Tmxr::terminal`]'s terminal answers what the client asks it.
struct Answers {
    /// DECRQM for mode 2026 as set, OSC 10 / 11 with its colours and
    /// `CSI ? 996 n` with its color scheme; else, as a terminal that knows
    /// none of them, not at all.
    sync: bool,
    /// The kitty keyboard query (`CSI ? u`), through the emulator.
    kitty: bool,
    /// XTVERSION (`CSI > q`) with this name and version; else, through the
    /// emulator, as tmxr (which tmux gives no modifyOtherKeys).
    version: Option<&'static str>,
    /// Typed just ahead of its answer to the first DA1 query.
    typed_before_da1: Option<Vec<u8>>,
    /// Whether the pty is the program's controlling terminal, as a shell
    /// would make it, or only its standard streams.
    controlling: bool,
}

impl Default for Answers {
    /// A terminal with the kitty protocol, and none of the rest.
    fn default() -> Self {
        Self {
            sync: false,
            kitty: true,
            version: None,
            typed_before_da1: None,
            controlling: true,
        }
    }
}

/// The first `args` list in a resurrect save (the test's one pane with any).
fn saved_args(save: &str) -> Vec<String> {
    let Some((_, rest)) = save.split_once("\"args\": [") else {
        return Vec::new();
    };
    let list = rest.split(']').next().unwrap();
    list.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

impl Drop for Tmxr {
    fn drop(&mut self) {
        let _ = tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
            .args(self.args(&["kill-server"]))
            .envs(self.env())
            .output();
    }
}

struct Screen {
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    emu: Arc<Mutex<Emulator>>,
    raw: Arc<Mutex<Vec<u8>>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    /// While set, the terminal reads nothing, as a stalled one would.
    paused: Arc<std::sync::atomic::AtomicBool>,
    /// [`Tmxr::attach_sync`]'s terminal answers with its light colours.
    #[cfg(unix)]
    light: Arc<std::sync::atomic::AtomicBool>,
}

impl Screen {
    /// Resize the terminal, as a user resizing the window.
    fn resize(&self, rows: u16, cols: u16) {
        self.emu.lock().unwrap().resize(rows, cols);
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
    }

    fn text(&self) -> String {
        self.emu.lock().unwrap().screen().contents()
    }

    /// Turn [`Tmxr::attach_sync`]'s terminal light, as foot on `SIGUSR2`:
    /// it answers OSC 10 and 11 with [`LIGHT_FG`] and [`LIGHT_BG`] from
    /// now on, and reports the change, as mode 2031 asks.
    #[cfg(unix)]
    fn turn_light(&self) {
        self.light.store(true, std::sync::atomic::Ordering::Relaxed);
        self.send(b"\x1b[?997;2n");
    }

    /// Stop reading the terminal's output (`true`), or start again.
    fn pause(&self, paused: bool) {
        self.paused
            .store(paused, std::sync::atomic::Ordering::Relaxed);
    }

    /// Wait until the terminal's title is `want`.
    fn wait_title(&self, want: &str) {
        let deadline = Instant::now() + TIMEOUT;
        while self.title() != want {
            assert!(
                Instant::now() < deadline,
                "title {:?}, not {want:?}",
                self.title()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The title the terminal was last given (OSC 0 / 2).
    fn title(&self) -> String {
        self.emu
            .lock()
            .unwrap()
            .title()
            .unwrap_or_default()
            .to_owned()
    }

    fn send(&self, bytes: &[u8]) {
        let mut w = self.writer.lock().unwrap();
        w.write_all(bytes).unwrap();
        w.flush().unwrap();
    }

    /// Wait until `pred` holds for the screen itself, cells and colours.
    fn wait_for_cells(&self, what: &str, pred: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !pred(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; status line: {:?}",
                self.status_cells()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait_for(&self, what: &str, pred: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let text = self.text();
            if pred(&text) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; screen:\n{text}\nraw tail: {:?}",
                String::from_utf8_lossy(
                    &self
                        .raw
                        .lock()
                        .unwrap()
                        .iter()
                        .rev()
                        .take(400)
                        .rev()
                        .copied()
                        .collect::<Vec<_>>()
                )
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Wait until the client has (or has not) asked its terminal for the
    /// mouse, so mouse input reaches it.
    fn wait_mouse(&self, on: bool) {
        let mode = || {
            format!(
                "{:?}",
                self.emu.lock().unwrap().screen().mouse_protocol_mode()
            )
        };
        let deadline = Instant::now() + TIMEOUT;
        while (mode() != "None") != on {
            assert!(
                Instant::now() < deadline,
                "mouse {on} never applied: {}",
                mode()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Send an SGR mouse event at a 0-based screen cell: `code` 0/1/2 a
    /// button, +32 a drag, 64/65 the wheel; `release` ends a click.
    fn mouse(&self, code: u8, col: u16, row: u16, release: bool) {
        let end = if release { 'm' } else { 'M' };
        self.send(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).as_bytes());
    }

    fn click(&self, code: u8, col: u16, row: u16) {
        self.mouse(code, col, row, false);
        self.mouse(code, col, row, true);
    }

    /// Wait for the client to exit, and then for what it wrote last (the
    /// modes it turned off, its exit message) to be read: the process can
    /// be gone while the terminal's reader thread has its last output still
    /// to read. Neither a Unix pty nor ConPTY says when that is done, so the
    /// output is taken as all read once [`OUTPUT_SETTLED`] passes with no
    /// more.
    fn wait_exit(&mut self) {
        let deadline = Instant::now() + TIMEOUT;
        while !matches!(self.child.try_wait(), Ok(Some(_))) {
            assert!(
                Instant::now() < deadline,
                "client did not exit; screen:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut read = self.raw.lock().unwrap().len();
        loop {
            std::thread::sleep(OUTPUT_SETTLED);
            let now = self.raw.lock().unwrap().len();
            if now == read || Instant::now() >= deadline {
                return;
            }
            read = now;
        }
    }

    /// The status line's cells: `(contents, fg, bg)`, colours as `Debug`
    /// text (`Rgb(r, g, b)`).
    fn status_cells(&self) -> Vec<(String, String, String)> {
        self.row_cells(ROWS - 1)
    }

    /// How many of the status line's cells are drawn reversed.
    fn status_reversed(&self) -> usize {
        let emu = self.emu.lock().unwrap();
        let screen = emu.screen();
        (0..COLS)
            .filter_map(|col| screen.cell(ROWS - 1, col))
            .filter(|c| c.inverse())
            .count()
    }

    /// One screen row's cells, as [`Screen::status_cells`].
    fn row_cells(&self, row: u16) -> Vec<(String, String, String)> {
        let emu = self.emu.lock().unwrap();
        let screen = emu.screen();
        (0..COLS)
            .filter_map(|col| screen.cell(row, col))
            .map(|c| {
                (
                    c.contents().to_owned(),
                    format!("{:?}", c.fgcolor()),
                    format!("{:?}", c.bgcolor()),
                )
            })
            .collect()
    }

    fn raw_text(&self) -> String {
        String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned()
    }

    /// The kitty keyboard flags the terminal was asked for, in order: each
    /// push (`CSI > flags u`) and set (`CSI = flags ; mode u`) as its
    /// `flags`.
    #[cfg(unix)]
    fn kitty_requests(&self) -> Vec<u8> {
        let raw = self.raw_text();
        raw.split("\x1b[")
            .skip(1)
            .filter_map(|seq| {
                let rest = seq.strip_prefix(['>', '='])?;
                let end = rest.find(|c: char| !(c.is_ascii_digit() || c == ';'))?;
                rest[end..].starts_with('u').then_some(())?;
                rest[..end].split(';').next()?.parse().ok()
            })
            .collect()
    }

    /// How many times the terminal was asked to pop kitty keyboard flags
    /// (`CSI < n u`).
    #[cfg(unix)]
    fn kitty_pops(&self) -> usize {
        let raw = self.raw_text();
        raw.split("\x1b[<")
            .skip(1)
            .filter(|seq| {
                let digits = seq.bytes().take_while(u8::is_ascii_digit).count();
                seq[digits..].starts_with('u')
            })
            .count()
    }

    /// Wait until the terminal's kitty keyboard flags are `want`.
    #[cfg(unix)]
    fn wait_kitty_flags(&self, want: u8) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let flags = self.emu.lock().unwrap().input_modes().kitty_flags;
            if flags == want {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "terminal flags {flags}, not {want}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Wait until what the terminal was sent satisfies `pred`.
    #[cfg(unix)]
    fn wait_for_raw(&self, what: &str, pred: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !pred(&self.raw_text()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

const PREFIX: &[u8] = b"\x02";

/// Set for the copy of this binary [`console_window_probe`] runs as.
#[cfg(windows)]
const CONSOLE_PROBE: &str = "TMXR_E2E_CONSOLE_PROBE";

/// Not a test: run by [`shell_commands_open_no_console_window`] through the
/// server, it prints whether its console has a window.
#[cfg(windows)]
#[test]
#[ignore = "a probe another test runs"]
fn console_window_probe() {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    if std::env::var_os(CONSOLE_PROBE).is_none() {
        return;
    }
    // SAFETY: takes no arguments and only reads this process's console.
    let window = unsafe { GetConsoleWindow() };
    println!("console-window={}", !window.is_null());
}

/// DECRQM for synchronized updates (mode 2026), which the client asks.
const SYNC_QUERY: &[u8] = b"\x1b[?2026$p";

/// The kitty keyboard protocol's query for the flags on (`CSI ? u`), which
/// the client asks; the emulator answers it unless the harness's terminal is
/// one without the protocol.
const KITTY_QUERY: &[u8] = b"\x1b[?u";

/// The primary device attributes query (DA1), which the client asks last
/// of its questions to the terminal.
const DA1_QUERY: &[u8] = b"\x1b[c";

/// The secondary device attributes query (DA2), and the harness's terminal's
/// answer to it, as xterm 390's: a VT420, which no one gives extended keys.
const DA2_QUERY: &[u8] = b"\x1b[>c";
const DA2_ANSWER: &[u8] = b"\x1b[>41;390;0c";

/// XTVERSION, the query for the terminal's name and version.
const XTVERSION_QUERY: &[u8] = b"\x1b[>q";

/// What [`Tmxr::attach_xterm`]'s terminal answers XTVERSION with, as xterm
/// 390 does.
#[cfg(unix)]
const XTERM_VERSION: &str = "XTerm(390)";

/// modifyOtherKeys level 2 on (tmux's `Eneks`), and off (`Dseks`).
#[cfg(unix)]
const MODIFY_OTHER_KEYS_ON: &str = "\x1b[>4;2m";
#[cfg(unix)]
const MODIFY_OTHER_KEYS_OFF: &str = "\x1b[>4m";

/// `bytes` with each `cut` taken out.
fn without(bytes: &[u8], cut: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(cut) {
            i += cut.len();
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// The default colours [`Tmxr::attach_sync`]'s terminal answers OSC 10 and
/// 11 with, as Alacritty does (its colours, ended as asked).
const TERMINAL_FG: &[u8] = b"\x1b]10;rgb:c0c0/caca/f5f5\x1b\\";
const TERMINAL_BG: &[u8] = b"\x1b]11;rgb:1a1a/1b1b/2626\x1b\\";

/// Its colours once [`Screen::turn_light`] has made it light.
const LIGHT_FG: &[u8] = b"\x1b]10;rgb:3434/3b3b/5858\x1b\\";
const LIGHT_BG: &[u8] = b"\x1b]11;rgb:e1e1/e2e2/e7e7\x1b\\";

/// What [`Tmxr::attach_sync`]'s terminal answers `CSI ? 996 n` with: a dark
/// color scheme, as foot does.
const TERMINAL_THEME: &[u8] = b"\x1b[?997;1n";

/// Where [`key_log_fixture`] logs the keys it reads, when a test starts it.
const KEY_LOG: &str = "TMXR_E2E_KEY_LOG";
/// Set, [`key_log_fixture`] asks for focus reports and logs them too.
const KEY_LOG_FOCUS: &str = "TMXR_E2E_KEY_LOG_FOCUS";
/// Set, [`key_log_fixture`] writes its value to the terminal (`\e` in it as
/// ESC), as a program asking for a key mode does, then `raw-on`, and logs
/// the bytes it reads, escaped, one read a line, rather than keys.
const KEY_LOG_RAW: &str = "TMXR_E2E_KEY_LOG_RAW";
/// Set with [`KEY_LOG_RAW`], [`key_log_fixture`] writes its value to the
/// terminal, as [`KEY_LOG_RAW`]'s, after logging each read but an answer
/// (`CSI ?`): a query asked again whenever the test sends a key.
const KEY_LOG_AFTER_READ: &str = "TMXR_E2E_KEY_LOG_AFTER_READ";

/// This test binary, copied as `name` into the test's directory, made to run
/// [`key_log_fixture`]: a program the navigator sees by that name that
/// records every key it is given, to the file `KEY_LOG` names in its
/// environment.
fn key_log_program(t: &Tmxr, name: &str) -> Vec<String> {
    fixture_program(t, name, "key_log_fixture")
}

/// This test binary, copied as `name` into the test's directory, made to run
/// only the ignored test `fixture`.
fn fixture_program(t: &Tmxr, name: &str, fixture: &str) -> Vec<String> {
    let me = std::env::current_exe().unwrap();
    let path = t
        .dir
        .path()
        .join(name)
        .with_extension(std::env::consts::EXE_EXTENSION);
    std::fs::copy(me, &path).unwrap();
    vec![
        path.display().to_string(),
        fixture.into(),
        "--exact".into(),
        "--ignored".into(),
        "--nocapture".into(),
    ]
}

/// The steps [`script_fixture`] runs, `|` between them.
const SCRIPT: &str = "TMXR_E2E_SCRIPT";

/// A pane program that runs steps ([`script_fixture`]) on every platform,
/// where a test would otherwise need a Unix shell. Copied once: Windows
/// will not copy over a copy that is running.
fn script_program(t: &Tmxr) -> Vec<String> {
    fixture_program(t, "script", "script_fixture")
}

/// The `-e` argument that hands [`script_program`] its `steps`.
fn script_env(steps: &str) -> String {
    format!("{SCRIPT}={steps}")
}

/// Not a test: the program [`script_program`] starts. Runs each step of
/// [`SCRIPT`] in turn, then waits to be killed: `print:TEXT` writes TEXT
/// (`\e` in it as ESC), `sleep:MS` sleeps, and `read` waits for a line of
/// input.
#[test]
#[ignore = "a fixture other tests run in a pane"]
fn script_fixture() {
    let Some(steps) = std::env::var_os(SCRIPT) else {
        return;
    };
    // Escapes reach the pane as written, not as a console's glyphs; and
    // with VT input on, as a program reading the mouse has it, ConPTY
    // hands the program's mouse modes on to the pane.
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT,
            ENABLE_LINE_INPUT,
            ENABLE_PROCESSED_INPUT,
            ENABLE_PROCESSED_OUTPUT,
            ENABLE_VIRTUAL_TERMINAL_INPUT,
            ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            GetStdHandle,
            STD_INPUT_HANDLE,
            STD_OUTPUT_HANDLE,
            SetConsoleMode,
        };
        // SAFETY: each sets the mode of this process's own console.
        let set = unsafe {
            SetConsoleMode(
                GetStdHandle(STD_OUTPUT_HANDLE),
                ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            ) != 0
                && SetConsoleMode(
                    GetStdHandle(STD_INPUT_HANDLE),
                    ENABLE_PROCESSED_INPUT
                        | ENABLE_LINE_INPUT
                        | ENABLE_ECHO_INPUT
                        | ENABLE_VIRTUAL_TERMINAL_INPUT,
                ) != 0
        };
        assert!(set, "console without VT processing");
    }
    let mut out = std::io::stdout();
    for step in steps.to_str().unwrap().split('|') {
        if let Some(text) = step.strip_prefix("print:") {
            out.write_all(text.replace(r"\e", "\x1b").as_bytes())
                .unwrap();
            out.flush().unwrap();
        } else if let Some(ms) = step.strip_prefix("sleep:") {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
        } else if step == "read" {
            std::io::stdin().read_line(&mut String::new()).unwrap();
        } else {
            panic!("unknown step {step:?}");
        }
    }
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Not a test: the program [`key_log_program`] starts. In raw mode, it logs
/// `ready`, then each key press it reads as `code modifiers`, one a line,
/// but a modifier or lock key alone (ConPTY's records for a chord it types
/// press Ctrl first, which ttyr reports);
/// with [`KEY_LOG_FOCUS`] set it asks for focus reports and logs each as
/// `FocusGained` or `FocusLost` (and on Unix, no keys); with [`KEY_LOG_RAW`]
/// set it logs bytes instead.
#[test]
#[ignore = "a fixture other tests run in a pane"]
fn key_log_fixture() {
    use ttyr::event::{
        Event,
        KeyEventKind,
    };
    let Some(log) = std::env::var_os(KEY_LOG) else {
        return;
    };
    let mut log = std::fs::File::create(log).unwrap();
    ttyr::terminal::enable_raw_mode().unwrap();
    if let Some(mode) = std::env::var_os(KEY_LOG_RAW) {
        let mode = mode.to_str().unwrap().replace(r"\e", "\x1b");
        print!("{mode}raw-on");
        std::io::stdout().flush().unwrap();
        writeln!(log, "ready").unwrap();
        let mut buf = [0u8; 256];
        loop {
            let n = std::io::stdin().read(&mut buf).unwrap();
            if n == 0 {
                return;
            }
            writeln!(log, "{}", buf[..n].escape_ascii()).unwrap();
            if let Some(after) = std::env::var_os(KEY_LOG_AFTER_READ)
                && !buf[..n].starts_with(b"\x1b[?")
            {
                print!("{}", after.to_str().unwrap().replace(r"\e", "\x1b"));
                std::io::stdout().flush().unwrap();
            }
        }
    }
    // On Windows the fixture read a focus event it never asked for (in the
    // navigator test), so focus is logged only when the test wants it.
    let focus = std::env::var_os(KEY_LOG_FOCUS).is_some();
    if focus {
        // The marker follows the mode, so a test that sees it on screen
        // knows the server has the mode too.
        ttyr::execute!(std::io::stdout(), ttyr::terminal::EnableFocusChange).unwrap();
        print!("focus-on");
        std::io::stdout().flush().unwrap();
    }
    let mut reader = ttyr::reader::Reader::open().unwrap();
    writeln!(log, "ready").unwrap();
    loop {
        match reader.read().unwrap() {
            Event::Key(k)
                if k.kind == KeyEventKind::Press && !tmxr_term::encode::is_modifier_key(k.key) =>
            {
                writeln!(log, "{:?} {:?}", k.key, k.modifiers).unwrap();
            }
            Event::FocusGained if focus => writeln!(log, "FocusGained").unwrap(),
            Event::FocusLost if focus => writeln!(log, "FocusLost").unwrap(),
            _ => {}
        }
    }
}

/// Make session `nav` a 3×3 grid, panes 0 to 8 in rows from the top left,
/// so each direction from the middle reaches a different pane.
fn pane_grid(t: &Tmxr) {
    for _ in 0..8 {
        t.run(&["split-window", "-t", "nav"]);
        t.run(&["select-layout", "-t", "nav", "tiled"]);
    }
    let mut cells: Vec<(u32, u32, String)> = t
        .run(&[
            "list-panes",
            "-t",
            "nav",
            "-F",
            "#{pane_top} #{pane_left} #{pane_index}",
        ])
        .lines()
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            (
                f[0].parse().unwrap(),
                f[1].parse().unwrap(),
                f[2].to_owned(),
            )
        })
        .collect();
    cells.sort();
    let order: Vec<&str> = cells.iter().map(|c| c.2.as_str()).collect();
    assert_eq!(order, ["0", "1", "2", "3", "4", "5", "6", "7", "8"]);
}

/// Press `keys` (h, j, k and l, as the terminal sends them) in the grid of
/// [`pane_grid`]: each direction out of the middle and back, then off each
/// edge, which wraps to the far side as tmux's does.
fn round_the_grid(t: &Tmxr, s: &Screen, form: &str, keys: [&[u8]; 4]) {
    let [h, j, k, l] = keys;
    t.run(&["select-pane", "-t", "nav:0.4"]);
    for (key, name, want) in [
        (l, "l", "5"),
        (h, "h", "4"),
        (h, "h", "3"),
        (l, "l", "4"),
        (j, "j", "7"),
        (k, "k", "4"),
        (k, "k", "1"),
        (j, "j", "4"),
        // Off an edge: 3 h wraps to 5, 5 l to 3, 1 k to 7, 7 j to 1.
        (h, "h", "3"),
        (h, "h", "5"),
        (l, "l", "3"),
        (l, "l", "4"),
        (k, "k", "1"),
        (k, "k", "7"),
        (j, "j", "1"),
    ] {
        s.send(key);
        t.wait_run(
            &["display-message", "-p", "-t", "nav", "#{pane_index}"],
            &format!("{form}{name} to pane {want}"),
            |o| o.trim() == want,
        );
    }
}

/// C-h / C-j / C-k / C-l as a terminal without kitty keys sends them.
const CTRL_HJKL_BYTES: [&[u8]; 4] = [b"\x08", b"\x0a", b"\x0b", b"\x0c"];

/// The Tokyo Night palette as `Debug` text of a vt1k colour.
fn rgb(hex: u32) -> String {
    format!("Rgb({}, {}, {})", hex >> 16, (hex >> 8) & 0xff, hex & 0xff)
}

/// Whether every colour on `s`'s status line is one of the 16 ANSI ones
/// (or the default), and some cell has one.
fn status_in_16_colours(s: &Screen) -> bool {
    let cells = s.status_cells();
    let in_16 = |c: &str| {
        c == "Default"
            || c.strip_prefix("Idx(")
                .and_then(|n| n.strip_suffix(')'))
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| n < 16)
    };
    cells.iter().all(|(_, fg, bg)| in_16(fg) && in_16(bg))
        && cells.iter().any(|(_, _, bg)| bg != "Default")
}

/// Whether `s`'s status line has no colour at all, and stands out by being
/// reversed (`rgb-colour none`, as tmux on a terminal without colours).
fn status_without_colour(s: &Screen) -> bool {
    s.status_cells()
        .iter()
        .all(|(_, fg, bg)| fg == "Default" && bg == "Default")
        && s.status_reversed() > 0
}
