//! One multiplexer under the oracle: its server, kept apart from any other
//! (its own socket label and directories), and for cases that attach, a
//! client on a pseudo-terminal whose screen the oracle reads.

use std::io::{
    Read,
    Write,
};
use std::path::{
    Path,
    PathBuf,
};
use std::process::Command;
use std::sync::atomic::{
    AtomicU32,
    Ordering,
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
    MasterPty,
    PtySize,
    native_pty_system,
};

use crate::{
    At,
    Case,
    Check,
    Mouse,
    Step,
    split_words,
};

/// Which multiplexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Tmux,
    Tmxr,
}

/// The session every case runs in.
const SESSION: &str = "o";

/// How long to wait for a server, a client or text to show.
const WAIT: Duration = Duration::from_secs(10);

/// Socket labels in use by this process: Windows pipe names are not kept
/// apart by a directory.
static NEXT_LABEL: AtomicU32 = AtomicU32::new(0);

/// Variables a server or client must not inherit: `TMUX` and `TMXR` would
/// point it at the multiplexer the tests run in, and the rest change the
/// colours tmxr's client is sent under `rgb-colour auto`
/// (`ColourDepth::resolve`), whatever terminal ran the oracle: `NO_COLOR`
/// would leave every colour out, so no case could find one.
const UNSET: &[&str] = &[
    "TMUX",
    "TMXR",
    "NO_COLOR",
    "TERM_PROGRAM",
    "COLORTERM",
    "WT_SESSION",
];

/// How to run this server's program: its socket and config arguments, and
/// its environment.
struct Invocation {
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

/// A running server, and its client if the case attaches one.
pub struct Server {
    pub side: Side,
    program: PathBuf,
    label: String,
    dir: tempfile::TempDir,
    config: PathBuf,
    client: Option<Client>,
    /// Commands started by `spawn` steps, ended with the server.
    spawned: Vec<std::process::Child>,
}

impl Server {
    /// Start `program` as `side` for `case`: its session, and its client.
    pub fn start(side: Side, program: &Path, case: &Case) -> Result<Self, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let config = match side {
            Side::Tmux => crate::tmux_conf(),
            Side::Tmxr => {
                let path = dir.path().join("tmxr.toml");
                std::fs::write(
                    &path,
                    "[resurrect]\nrestore-on-start = false\nauto-save-minutes = 0\n",
                )
                .map_err(|e| e.to_string())?;
                path
            }
        };
        let label = format!(
            "oracle-{}-{}",
            std::process::id(),
            NEXT_LABEL.fetch_add(1, Ordering::Relaxed)
        );
        let mut server = Self {
            side,
            program: program.to_owned(),
            label,
            dir,
            config,
            client: None,
            spawned: Vec::new(),
        };
        let (cols, rows) = case.size;
        let (cols, rows) = (cols.to_string(), rows.to_string());
        let mut new = vec!["new-session", "-d", "-s", SESSION, "-x", &cols, "-y", &rows];
        let steps;
        let pane = crate::pane_program().display().to_string();
        if let Some(program) = &case.program {
            new.extend(["/bin/sh", "-c", program]);
        } else if let Some(pane_steps) = &case.pane {
            let path = server.dir.path().join("pane.toml");
            let text = toml::to_string(&crate::PaneSteps {
                steps: pane_steps.clone(),
            })
            .map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            steps = path.display().to_string();
            new.extend([pane.as_str(), steps.as_str()]);
        }
        server.run_args(&new)?;
        if case.attach {
            server.client = Some(Client::attach(
                &server,
                case.size,
                case.terminal.as_deref(),
            )?);
        }
        Ok(server)
    }

    /// The program with this server's socket, config and environment.
    fn base(&self) -> Invocation {
        let args = vec![
            "-L".to_owned(),
            self.label.clone(),
            "-f".to_owned(),
            self.config.display().to_string(),
        ];
        let d = self.dir.path().display().to_string();
        let mut env = vec![
            ("TMUX_TMPDIR".to_owned(), d.clone()),
            ("TMXR_TMPDIR".to_owned(), d.clone()),
            ("XDG_DATA_HOME".to_owned(), d.clone()),
            ("XDG_STATE_HOME".to_owned(), d.clone()),
            ("XDG_CONFIG_HOME".to_owned(), d),
            // Over SSH tmxr leaves the desktop's clipboard alone
            // (`clipboard::Local::copy`): a case that copies must not
            // overwrite it.
            ("SSH_CONNECTION".to_owned(), String::new()),
        ];
        if cfg!(unix) {
            env.push(("SHELL".to_owned(), "/bin/sh".to_owned()));
        }
        Invocation {
            program: self.program.clone(),
            args,
            env,
        }
    }

    fn command(&self, words: &[&str]) -> Command {
        let base = self.base();
        let mut cmd = tmxr_term::child::command(base.program);
        cmd.args(base.args).args(words);
        for (k, v) in base.env {
            cmd.env(k, v);
        }
        for k in UNSET {
            cmd.env_remove(k);
        }
        cmd
    }

    fn run_args(&self, words: &[&str]) -> Result<String, String> {
        let out = self.command(words).output().map_err(|e| e.to_string())?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
        if !out.status.success() {
            return Err(format!("{words:?}: {}", text(&out.stderr).trim_end()));
        }
        Ok(text(&out.stdout).trim_end().to_owned())
    }

    /// Run a command line.
    pub fn run(&self, line: &str) -> Result<String, String> {
        let words = split_words(line);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        self.run_args(&words)
    }

    /// The client's screen, if the case attached one.
    pub fn screen(&self) -> Option<String> {
        self.client.as_ref().map(Client::screen)
    }

    fn client(&self) -> Result<&Client, String> {
        self.client
            .as_ref()
            .ok_or_else(|| "the case needs attach = true".into())
    }

    /// Do `step`.
    pub fn step(&mut self, step: &Step) -> Result<(), String> {
        match step {
            Step::Run(line) => self.run(line).map(drop),
            Step::Spawn(line) => {
                let words = split_words(line);
                let words: Vec<&str> = words.iter().map(String::as_str).collect();
                let child = self
                    .command(&words)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|e| e.to_string())?;
                self.spawned.push(child);
                std::thread::sleep(Duration::from_millis(300));
                Ok(())
            }
            Step::Keys(keys) => self.client()?.send(keys.as_bytes()),
            Step::Mouse(m) => self.mouse(m),
            Step::Sleep(secs) => {
                std::thread::sleep(Duration::from_secs_f64(*secs));
                Ok(())
            }
            Step::WaitText(text) => {
                let c = self.client()?;
                let deadline = Instant::now() + WAIT;
                while !c.screen().contains(text.as_str()) {
                    if Instant::now() > deadline {
                        return Err(format!("{text:?} never showed:\n{}", c.screen()));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(())
            }
            Step::WaitOutput { command, contains } => {
                let deadline = Instant::now() + WAIT;
                loop {
                    let out = self.run(command)?;
                    if out.contains(contains.as_str()) {
                        return Ok(());
                    }
                    if Instant::now() > deadline {
                        return Err(format!("{contains:?} never showed in {command}:\n{out}"));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    fn mouse(&self, m: &Mouse) -> Result<(), String> {
        let c = self.client()?;
        let at = c.locate(&m.at)?;
        let b = u32::from(m.button.saturating_sub(1));
        match m.action.as_str() {
            "click" => {
                c.sgr(b, at, true)?;
                c.sgr(b, at, false)
            }
            // The press and release in one write, as a touchpad's tap or a
            // quick click reaches the terminal: tmux reads them together.
            "tap" => {
                let (col, row) = (at.0 + 1, at.1 + 1);
                c.send(format!("\x1b[<{b};{col};{row}M\x1b[<{b};{col};{row}m").as_bytes())
            }
            // Every press and release in one write: how quickly the presses
            // arrive decides a double click, and a busy runner must not.
            "double-click" | "triple-click" => {
                let n = if m.action == "double-click" { 2 } else { 3 };
                let (col, row) = (at.0 + 1, at.1 + 1);
                let bytes = format!("\x1b[<{b};{col};{row}M\x1b[<{b};{col};{row}m").repeat(n);
                c.send(bytes.as_bytes())
            }
            "down" => c.sgr(b, at, true),
            "up" => c.sgr(b, at, false),
            "wheel-up" => c.sgr(64, at, true),
            "wheel-down" => c.sgr(65, at, true),
            "wheel-left" => c.sgr(66, at, true),
            "wheel-right" => c.sgr(67, at, true),
            // Motion with no button held, as a terminal reports it in mode
            // 1003: button 3 plus the motion bit.
            "move" => c.sgr(35, at, true),
            "drag" => {
                let to = c.locate(m.to.as_ref().ok_or("drag needs `to`")?)?;
                c.sgr(b, at, true)?;
                let steps = 4;
                for i in 1..=steps {
                    let lerp = |a: u16, z: u16| {
                        let (a, z) = (i32::from(a), i32::from(z));
                        u16::try_from(a + (z - a) * i / steps).unwrap_or(0)
                    };
                    c.sgr(b + 32, (lerp(at.0, to.0), lerp(at.1, to.1)), true)?;
                }
                c.sgr(b, to, false)
            }
            other => Err(format!("unknown mouse action {other}")),
        }
    }

    /// Read `check`.
    pub fn read(&mut self, check: &Check) -> Result<String, String> {
        match check {
            Check::Format { format, .. } => {
                self.run_args(&["display-message", "-p", "-t", SESSION, format])
            }
            Check::Command { command, .. } => self.run(command),
            Check::Screen {
                screen_contains, ..
            } => Ok(self
                .client()?
                .screen()
                .contains(screen_contains.as_str())
                .to_string()),
            Check::Background {
                screen_background, ..
            } => Ok(self.client()?.background_runs(*screen_background)),
            Check::Received {
                terminal_received, ..
            } => Ok(self.client()?.received(terminal_received).to_string()),
            Check::Find { screen_find, .. } => {
                let at = At::Text {
                    text: screen_find.clone(),
                    row: None,
                    dx: 0,
                };
                Ok(self
                    .client()?
                    .locate(&at)
                    .map_or_else(|_| "none".to_owned(), |(c, r)| format!("{c},{r}")))
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.run_args(&["kill-server"]);
        for child in &mut self.spawned {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A client attached on a pseudo-terminal.
pub struct Client {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    parser: Arc<Mutex<vt1k::Parser>>,
    /// Everything the client has written to its terminal.
    raw: Arc<Mutex<Vec<u8>>>,
    _master: Box<dyn MasterPty + Send>,
    _child: Box<dyn portable_pty::Child + Send + Sync>,
    rows: u16,
}

impl Client {
    /// Attach a client to `server`'s session in a terminal of `cols` and
    /// `rows` that answers XTVERSION with `version`, if any.
    fn attach(
        server: &Server,
        (cols, rows): (u16, u16),
        version: Option<&str>,
    ) -> Result<Self, String> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| e.to_string())?;
        let base = server.base();
        let mut cmd = CommandBuilder::new(base.program);
        cmd.args(base.args);
        cmd.args(["attach", "-t", SESSION]);
        for (k, v) in base.env {
            cmd.env(k, v);
        }
        for k in UNSET {
            cmd.env_remove(k);
        }
        cmd.env("TERM", "xterm-256color");
        // A UTF-8 locale, whatever ran the oracle: tmux draws as Unicode for
        // one, and tmxr's `glyphs auto` reads the locale too, so a host one
        // that is not UTF-8 would give each its own fallback. Not unset,
        // which tmux reads as no UTF-8 and tmxr as Unicode.
        cmd.env("LC_ALL", "C.UTF-8");
        cmd.cwd(server.dir.path());
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = Arc::new(Mutex::new(
            pair.master.take_writer().map_err(|e| e.to_string())?,
        ));
        let size = |n| std::num::NonZeroU16::new(n).ok_or("a client size of 0");
        let parser = Arc::new(Mutex::new(vt1k::Parser::new(size(rows)?, size(cols)?, 0)));
        let feed = Arc::clone(&parser);
        let answer = Arc::clone(&writer);
        let raw = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&raw);
        let version = version.map(|v| format!("\x1bP>|{v}\x1b\\").into_bytes());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                feed.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .process(&buf[..n]);
                log.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(&buf[..n]);
                // A device-attributes query and a cursor position report
                // answered as a terminal would, so nothing waits on one:
                // Windows' own ConPTY asks where the cursor is before it
                // draws anything. XTVERSION ahead of DA1, as the case says.
                let answers = [
                    (&b"\x1b[>q"[..], version.as_deref()),
                    (b"\x1b[c", Some(&b"\x1b[?62;22c"[..])),
                    (b"\x1b[6n", Some(b"\x1b[1;1R")),
                ];
                for (query, reply) in answers {
                    let Some(reply) = reply else {
                        continue;
                    };
                    if buf[..n].windows(query.len()).any(|w| w == query) {
                        let mut w = answer
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let _ = w.write_all(reply);
                    }
                }
            }
        });
        let client = Self {
            writer,
            parser,
            raw,
            _master: pair.master,
            _child: child,
            rows,
        };
        // Attached: the status line drawn; and the mouse asked for, which
        // mouse steps need.
        let deadline = Instant::now() + WAIT;
        loop {
            let ready = {
                let p = client.lock();
                p.screen().mouse_protocol_mode() != vt1k::MouseProtocolMode::None
                    && !p.screen().contents().trim().is_empty()
            };
            if ready {
                break;
            }
            if Instant::now() > deadline {
                return Err(format!("client never ready:\n{}", client.screen()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(300));
        Ok(client)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, vt1k::Parser> {
        self.parser
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn send(&self, bytes: &[u8]) -> Result<(), String> {
        let mut w = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        w.write_all(bytes)
            .and_then(|()| w.flush())
            .map_err(|e| e.to_string())?;
        drop(w);
        std::thread::sleep(Duration::from_millis(80));
        Ok(())
    }

    /// An SGR mouse report: button code `b` at `(col, row)`, pressed or let
    /// go.
    fn sgr(&self, b: u32, (col, row): (u16, u16), press: bool) -> Result<(), String> {
        let end = if press { 'M' } else { 'm' };
        self.send(format!("\x1b[<{b};{};{}{end}", col + 1, row + 1).as_bytes())
    }

    /// Whether the client has written `bytes` to its terminal.
    fn received(&self, bytes: &str) -> bool {
        let raw = self
            .raw
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        bytes.is_empty() || raw.windows(bytes.len()).any(|w| w == bytes.as_bytes())
    }

    /// The screen's text, row by row.
    pub fn screen(&self) -> String {
        self.lock().screen().contents()
    }

    /// The runs of cells drawn on palette colour `index`, `row:from-to`
    /// each, row by row.
    fn background_runs(&self, index: u8) -> String {
        let parser = self.lock();
        let screen = parser.screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let mut runs = Vec::new();
        for row in 0..rows {
            let on = |col| {
                screen
                    .cell(row, col)
                    .is_some_and(|c| c.bgcolor() == vt1k::Color::Idx(index))
            };
            let mut col = 0;
            while col < cols {
                if on(col) {
                    let from = col;
                    while col + 1 < cols && on(col + 1) {
                        col += 1;
                    }
                    runs.push(format!("{row}:{from}-{col}"));
                }
                col += 1;
            }
        }
        runs.join(" ")
    }

    /// The cell `at` names on the screen now.
    fn locate(&self, at: &At) -> Result<(u16, u16), String> {
        match at {
            At::Cell([col, row]) => Ok((*col, *row)),
            At::Text { text, row, dx } => {
                let p = self.lock();
                let (rows, cols) = tmxr_term::screen_size(p.screen());
                let only = row.map(|r| {
                    if r < 0 {
                        u16::try_from(i32::from(self.rows) + r).unwrap_or(0)
                    } else {
                        u16::try_from(r).unwrap_or(0)
                    }
                });
                p.screen()
                    .rows(0, cols)
                    .enumerate()
                    .take(usize::from(rows))
                    .filter(|(r, _)| only.is_none_or(|o| usize::from(o) == *r))
                    .find_map(|(r, line)| {
                        let byte = line.find(text.as_str())?;
                        let col = line[..byte].chars().count();
                        Some((u16::try_from(col).ok()? + dx, u16::try_from(r).ok()?))
                    })
                    .ok_or_else(|| {
                        format!("{text:?} is not on the screen:\n{}", p.screen().contents())
                    })
            }
        }
    }
}
