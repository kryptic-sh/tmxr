//! A pane's terminal emulator: `vt1k` plus what vt1k hands to its host.

use std::num::NonZeroU16;
use std::path::PathBuf;

use crate::dcs::{
    Dcs,
    DcsSplitter,
};
use crate::encode::{
    ExtendedKeys,
    InputModes,
    KITTY_FLAGS_ENCODED,
};
use crate::modes::{
    ModeSplitter,
    Piece,
};
use crate::sync::{
    Frame,
    Hold,
    SYNC_TIMEOUT,
    Shown,
};

mod snapshot;

pub use snapshot::SnapshotError;

/// Most kitty keyboard flag sets a pane keeps. The protocol asks a terminal
/// to cap the stack, dropping the oldest entry on a push to a full one, so a
/// program cannot grow it without end; the size is the terminal's choice.
const KITTY_STACK_LIMIT: usize = 16;

/// `screen`'s rows and columns, which vt1k keeps nonzero, as numbers.
pub fn screen_size(screen: &vt1k::Screen) -> (u16, u16) {
    let (rows, cols) = screen.size();
    (rows.get(), cols.get())
}

/// The screen row input mark `mark` (as [`Hooks::input_mark`] keeps it) is
/// on with `history` lines of history: `None` once it scrolled off the top,
/// or where the history it counted is gone.
fn input_mark_row((marked_history, row, _): (usize, u16, u16), history: usize) -> Option<usize> {
    usize::from(row).checked_sub(history.checked_sub(marked_history)?)
}

/// Whether input mark `mark` is off the normal screen it marks, with
/// `history` lines of history: on a row fewer rows took (they take those
/// below the cursor first), or past the columns. Never while the alternate
/// screen shows, which the normal screen keeps its size under until it
/// goes.
fn input_mark_off_screen(mark: (usize, u16, u16), screen: &vt1k::Screen, history: usize) -> bool {
    if screen.alternate_screen() {
        return false;
    }
    let (rows, cols) = screen_size(screen);
    mark.2 > cols || input_mark_row(mark, history).is_some_and(|row| row >= usize::from(rows))
}

/// A screen dimension as vt1k takes it: at least 1, as tmux's
/// `PANE_MINIMUM`.
fn dimension(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// Shell integration events from OSC 133 (`A`, `C`, `D`) marks, in order of
/// arrival during [`Emulator::process`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellMark {
    /// OSC 133;A — shell prompt started (`pane-shell-prompt`).
    Prompt,
    /// OSC 133;C — command execution started (`pane-command-started`).
    CommandStarted,
    /// OSC 133;D — command execution finished (`pane-command-finished`).
    CommandFinished,
}

/// Side-channel state collected while parsing a pane's output.
#[derive(Debug, Default)]
pub struct Hooks {
    /// Rows the main screen's history has lost off its top: with the
    /// history's length and a screen row, a line's number for good, which
    /// the shell's prompt marks are kept by.
    dropped: usize,
    /// Lines the shell marked as a prompt's start (OSC 133 A) and an
    /// output's (C), by number, as tmux's `GRID_LINE_START_PROMPT` /
    /// `_OUTPUT` line flags.
    prompts: std::collections::BTreeSet<usize>,
    outputs: std::collections::BTreeSet<usize>,
    title: Option<String>,
    bell: bool,
    /// OSC 52 payloads (`(selection, base64 data)`) waiting to be forwarded.
    clipboard: Vec<(String, String)>,
    /// Working directory announced by the shell (OSC 7 / OSC 9;9).
    cwd: Option<PathBuf>,
    /// Bytes to write back to the program: answers to terminal queries.
    replies: Vec<u8>,
    /// xterm `modifyOtherKeys` level set with `CSI > 4 ; n m`, or given by
    /// `extended-keys always`.
    modify_other_keys: u8,
    /// The level the program itself asked for with `CSI > 4 ; n m`.
    asked_keys: u8,
    /// The `extended-keys` option as output arrives: `off` ignores a
    /// `CSI > 4 ; n m`, as tmux's input_csi_dispatch_sgr_other.
    extended_keys: ExtendedKeys,
    /// The `cursor-style` option as output arrives, as DECSCUSR's `Ps`: the
    /// cursor DECRQSS and DECRQM's mode 12 report while the program has
    /// set no shape, as tmux's.
    cursor_style_option: u8,
    /// kitty keyboard flags stacks (`CSI > f u` pushes, `CSI < n u` pops),
    /// the main screen's then the alternate's: the protocol keeps one per
    /// screen, so a program that leaves the alternate screen without
    /// popping leaves the main screen's keys as they were.
    kitty_flags: [Vec<u8>; 2],
    /// `kitty-keys off`: kitty flag pushes, pops, sets and queries are
    /// ignored, and both stacks stay empty, so keys go legacy and programs
    /// probing for the protocol see none.
    kitty_off: bool,
    /// The queries the server answers, from the last [`Emulator::process`],
    /// each with where in `replies` its answer goes.
    queries: Vec<(usize, Query)>,
    /// The cursor's colour as RGB (OSC 12; OSC 112 resets it), which a
    /// full reset keeps, as tmux's.
    cursor_colour: Option<u32>,
    /// The default foreground and background the program set as RGB (OSC
    /// 10 / 11; OSC 110 / 111 or a full reset clear them), as tmux's pane
    /// palette's `fg` / `bg`.
    palette_fg: Option<u32>,
    palette_bg: Option<u32>,
    /// Where the shell's input starts, from its OSC 133;B prompt mark:
    /// (lines of history then, screen row, column).
    input_mark: Option<(usize, u16, u16)>,
    /// Whether a program's synchronized output holds what the screen
    /// shows ([`Emulator::set_holds_sync`]).
    holds_sync: bool,
    /// The hold in progress, from a `CSI ? 2026 h`.
    hold: Option<Hold>,
    /// Per-cell pixel dimensions, for XTWINOPS `CSI 14 t` / `16 t`.
    cell_xpixel: u16,
    cell_ypixel: u16,
    /// OSC 133 `A`/`C`/`D` marks seen since the last [`Emulator::take_shell_marks`].
    shell_marks: Vec<ShellMark>,
}

impl vt1k::Callbacks for Hooks {
    fn audible_bell(&mut self, _: &mut vt1k::Screen) {
        self.bell = true;
    }

    fn on_scroll(&mut self, _: vt1k::capture::RowContents<'_>, alternate_screen: bool) {
        if !alternate_screen {
            self.dropped += 1;
        }
    }

    fn set_window_title(&mut self, _: &mut vt1k::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).into_owned());
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt1k::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let p = |i: usize| params.get(i).and_then(|v| v.first()).copied();
        match (i1, c) {
            // DA1: a VT100 with advanced video, as tmux built without
            // sixel says (tmxr draws no sixel images).
            (None, 'c') if p(0).unwrap_or(0) == 0 => self.replies.extend(b"\x1b[?1;2c"),
            // DA2: tmux reports terminal type 84.
            (Some(b'>'), 'c') => self.replies.extend(b"\x1b[>84;0;0c"),
            // XTVERSION: tmxr's name and version (its `#{version}`), as
            // tmux answers with its own.
            (Some(b'>'), 'q') if p(0).unwrap_or(0) == 0 => {
                let version = format!("\x1bP>|tmxr {}\x1b\\", env!("CARGO_PKG_VERSION"));
                self.replies.extend(version.into_bytes());
            }
            // DECRQM, as tmux 3.8's input_csi_dispatch: whether an ANSI
            // mode or a DEC private one is set.
            (Some(b'$'), 'p') => {
                if let Some(mode) = p(0).filter(|&m| m > 0) {
                    let state = match mode {
                        4 => set_or_reset(screen.insert_mode()),
                        _ => NOT_RECOGNISED,
                    };
                    self.replies
                        .extend(format!("\x1b[{mode};{state}$y").into_bytes());
                }
            }
            (Some(b'?'), 'p') if i2 == Some(b'$') => {
                if let Some(mode) = p(0).filter(|&m| m > 0) {
                    let state = self.private_mode(screen, mode);
                    self.replies
                        .extend(format!("\x1b[?{mode};{state}$y").into_bytes());
                }
            }
            // DSR: status and cursor position (1-based).
            (Some(b'?'), 'n') if p(0) == Some(996) => {
                self.queries.push((self.replies.len(), Query::Theme));
            }
            (None, 'n') => match p(0) {
                Some(5) => self.replies.extend(b"\x1b[0n"),
                Some(6) => {
                    let (row, col) = screen.cursor_position();
                    self.replies
                        .extend(format!("\x1b[{};{}R", row + 1, col + 1).into_bytes());
                }
                _ => {}
            },
            // As tmux's INPUT_CSI_MODSET: a level but 1 or 2 is none, or 1
            // under `extended-keys always`.
            (Some(b'>'), 'm') if p(0) == Some(4) && self.extended_keys != ExtendedKeys::Off => {
                self.asked_keys = match p(1) {
                    Some(n @ (1 | 2)) => n as u8,
                    _ => 0,
                };
                self.modify_other_keys = self
                    .asked_keys
                    .max(u8::from(self.extended_keys == ExtendedKeys::Always));
            }
            // INPUT_CSI_MODOFF: `CSI > 4 n` is likewise none, whatever else
            // the option is.
            (Some(b'>'), 'n') if p(0) == Some(4) => {
                self.asked_keys = 0;
                self.modify_other_keys = u8::from(self.extended_keys == ExtendedKeys::Always);
            }
            // Under `kitty-keys off` nothing changes a stack or answers a
            // query, so a program probing for the protocol sees none and falls
            // back.
            (Some(b'>' | b'<' | b'=' | b'?'), 'u') if self.kitty_off => {}
            (Some(b'>'), 'u') => {
                let stack = self.kitty_stack(screen);
                if stack.len() >= KITTY_STACK_LIMIT {
                    stack.remove(0);
                }
                stack.push(p(0).unwrap_or(0) as u8);
            }
            (Some(b'<'), 'u') => {
                let stack = self.kitty_stack(screen);
                for _ in 0..p(0).unwrap_or(1).max(1) {
                    stack.pop();
                }
            }
            (Some(b'='), 'u') => {
                let flags = p(0).unwrap_or(0) as u8;
                let stack = self.kitty_stack(screen);
                let top = stack.last().copied().unwrap_or(0);
                let new = match p(1).unwrap_or(1) {
                    2 => top | flags,
                    3 => top & !flags,
                    _ => flags,
                };
                match stack.last_mut() {
                    Some(t) => *t = new,
                    None => stack.push(new),
                }
            }
            // Synchronized output, as tmux 3.8's input_csi_dispatch_sm_private
            // and _rm_private: `h` holds what the screen shows now, and
            // another while held puts its end off; `l` lets it go.
            (Some(b'?'), 'h' | 'l')
                if i2.is_none() && params.iter().any(|&p| p == [SYNCHRONIZED_OUTPUT]) =>
            {
                if c == 'l' {
                    self.hold = None;
                } else if self.holds_sync {
                    let until = std::time::Instant::now() + SYNC_TIMEOUT;
                    match self.hold.as_mut() {
                        Some(hold) => hold.until = until,
                        None => {
                            let frame = Frame::of(screen, self.cursor_colour);
                            self.hold = Some(Hold { frame, until });
                        }
                    }
                }
            }
            // Kitty keyboard query: report the current flags tmxr encodes,
            // so programs that probe for the protocol get a truthful answer.
            (Some(b'?'), 'u') => {
                let flags = self.kitty_top(screen) & KITTY_FLAGS_ENCODED;
                self.replies.extend(format!("\x1b[?{flags}u").into_bytes());
            }
            // Window operations (XTWINOPS), as tmux's `input_csi_dispatch_winops`:
            // 14 = pane size in pixels, 16 = cell size in pixels, 18 = pane size in cells.
            (None, 't') if i2.is_none() && params.len() == 1 => match p(0) {
                Some(14) => {
                    let (rows, cols) = screen_size(screen);
                    let h = u32::from(rows) * u32::from(self.cell_ypixel);
                    let w = u32::from(cols) * u32::from(self.cell_xpixel);
                    self.replies.extend(format!("\x1b[4;{h};{w}t").into_bytes());
                }
                Some(16) => {
                    self.replies.extend(
                        format!("\x1b[6;{};{}t", self.cell_ypixel, self.cell_xpixel).into_bytes(),
                    );
                }
                Some(18) => {
                    let (rows, cols) = screen_size(screen);
                    self.replies
                        .extend(format!("\x1b[8;{rows};{cols}t").into_bytes());
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, screen: &mut vt1k::Screen, params: &[&[u8]]) {
        match params {
            // Shell integration (FinalTerm / OSC 133): B ends the prompt, so
            // the input starts at the cursor; A (a new prompt), C (the
            // command runs) and D (it finished) end that input.
            [b"133", b"B", ..] => {
                let (row, col) = screen.cursor_position();
                self.input_mark = Some((screen.scrollback_len(), row, col));
            }
            [b"133", mark @ (b"A" | b"C" | b"D"), ..] => {
                self.input_mark = None;
                self.shell_marks.push(match *mark {
                    b"A" => ShellMark::Prompt,
                    b"C" => ShellMark::CommandStarted,
                    _ => ShellMark::CommandFinished,
                });
                // The cursor's line starts a prompt (A) or an output (C).
                if !screen.alternate_screen() && *mark != b"D" {
                    let row = usize::from(screen.cursor_position().0);
                    let line = self.dropped + screen.scrollback_len() + row;
                    let marks = if *mark == b"A" {
                        &mut self.prompts
                    } else {
                        &mut self.outputs
                    };
                    marks.insert(line);
                }
            }
            // A title holding `;` arrives split, which vt1k leaves alone:
            // all of it after the first `;` is the title, as xterm reads it.
            [b"0" | b"2", rest @ ..] if rest.len() > 1 => {
                self.title = Some(String::from_utf8_lossy(&rest.join(&b';')).into_owned());
            }
            // The cursor's colour, as tmux's input_osc_12: one it cannot
            // read changes nothing. Queries (`?`) are not answered.
            [b"12", spec @ ..] if !spec.is_empty() => {
                let spec = String::from_utf8_lossy(&spec.join(&b';')).into_owned();
                if let Some(rgb) = tmxr_command::colour::parse_x11(&spec) {
                    self.cursor_colour = Some(rgb);
                }
            }
            [b"112"] | [b"112", b""] => self.cursor_colour = None,
            // The default colours, as tmux's input_osc_10 / _11; a query
            // never gets here (`modes::Piece::ColourQuery`).
            [which @ (b"10" | b"11"), spec @ ..] if !spec.is_empty() => {
                let spec = String::from_utf8_lossy(&spec.join(&b';')).into_owned();
                if let Some(rgb) = tmxr_command::colour::parse_x11(&spec) {
                    match *which {
                        b"10" => self.palette_fg = Some(rgb),
                        _ => self.palette_bg = Some(rgb),
                    }
                }
            }
            [b"110"] | [b"110", b""] => self.palette_fg = None,
            [b"111"] | [b"111", b""] => self.palette_bg = None,
            [b"7", uri, ..] => {
                if let Some(path) = file_uri_path(&String::from_utf8_lossy(uri)) {
                    self.cwd = Some(path);
                }
            }
            [b"9", b"9", path, ..] => {
                let path = String::from_utf8_lossy(path);
                let path = path.trim_matches('"');
                if !path.is_empty() {
                    self.cwd = Some(PathBuf::from(path));
                }
            }
            _ => {}
        }
    }
}

/// The DEC private mode a program brackets a redraw in.
const SYNCHRONIZED_OUTPUT: u16 = 2026;

/// DECRQM's answer for a mode it knows nothing of.
const NOT_RECOGNISED: u8 = 0;
/// DECRQM's answer for a mode that is always reset.
const PERMANENTLY_RESET: u8 = 4;

/// DECRQM's answer for a mode that is `set` or not.
fn set_or_reset(set: bool) -> u8 {
    if set { 1 } else { 2 }
}

impl Hooks {
    /// The kitty flags stack of the screen showing.
    fn kitty_stack(&mut self, screen: &vt1k::Screen) -> &mut Vec<u8> {
        &mut self.kitty_flags[usize::from(screen.alternate_screen())]
    }

    /// The kitty flags the screen showing has set: its stack's top, or
    /// none.
    fn kitty_top(&self, screen: &vt1k::Screen) -> u8 {
        self.kitty_flags[usize::from(screen.alternate_screen())]
            .last()
            .copied()
            .unwrap_or(0)
    }

    /// DECRQM's answer for DEC private mode `mode`, as tmux 3.8's
    /// `INPUT_CSI_QUERY_PRIVATE`, from what the screen keeps.
    fn private_mode(&self, screen: &vt1k::Screen, mode: u16) -> u8 {
        use vt1k::{
            MouseProtocolEncoding,
            MouseProtocolMode,
        };
        match mode {
            1 => set_or_reset(screen.application_cursor()),
            // tmxr, as tmux, has no 132-column mode.
            3 => PERMANENTLY_RESET,
            6 => set_or_reset(screen.origin_mode()),
            7 => set_or_reset(screen.autowrap()),
            12 => set_or_reset(self.cursor_blinks(screen)),
            25 => set_or_reset(!screen.hide_cursor()),
            47 | 1047 | 1049 => set_or_reset(screen.alternate_screen()),
            1000 => set_or_reset(screen.mouse_protocol_mode() == MouseProtocolMode::PressRelease),
            1002 => set_or_reset(screen.mouse_protocol_mode() == MouseProtocolMode::ButtonMotion),
            1003 => set_or_reset(screen.mouse_protocol_mode() == MouseProtocolMode::AnyMotion),
            1004 => set_or_reset(screen.focus_reports()),
            1005 => set_or_reset(screen.mouse_utf8()),
            1006 => set_or_reset(screen.mouse_protocol_encoding() == MouseProtocolEncoding::Sgr),
            2004 => set_or_reset(screen.bracketed_paste()),
            SYNCHRONIZED_OUTPUT => set_or_reset(self.hold.is_some()),
            // Theme updates: tmxr sends a pane no `CSI ? 997 n` unasked, so
            // the mode is never on, whatever the program set.
            2031 => set_or_reset(false),
            _ => NOT_RECOGNISED,
        }
    }

    /// Whether the cursor blinks, as tmux's mode 12 report has it: as the
    /// program set it with DECSCUSR or mode 12, else as `cursor-style`
    /// says. (tmux also takes a `CSI ? 12 l` on the terminal's own shape as
    /// the program's; vt1k does not keep that apart from never setting it,
    /// so `cursor-style` answers for it here.)
    fn cursor_blinks(&self, screen: &vt1k::Screen) -> bool {
        if screen.cursor_style().decscusr() != 0 || screen.cursor_blinking() {
            screen.cursor_blinking()
        } else {
            self.cursor_style_option % 2 == 1
        }
    }

    /// The answer to a DECRQSS asking for `setting`, as tmux's
    /// input_handle_decrqss: the cursor's style (` q`), as DECSCUSR's
    /// `Ps`, is the only setting it reports.
    fn decrqss(&self, screen: &vt1k::Screen, setting: &[u8]) -> Vec<u8> {
        if !setting.starts_with(b" q") {
            return b"\x1bP0$r\x1b\\".to_vec();
        }
        // The program's shape, blinking as its last mode 12 said, as tmux
        // keeps the two apart; else the option's.
        let ps = match screen.cursor_style().decscusr() {
            0 => self.cursor_style_option,
            shape => shape.div_ceil(2) * 2 - u8::from(screen.cursor_blinking()),
        };
        format!("\x1bP1$r q{ps} q\x1b\\").into_bytes()
    }
}

/// Whether panes' tmux passthrough can be taken out and forwarded.
///
/// Windows' built-in ConPTY forwards a program's DCS but drops its closing
/// `ESC \` (seen on Windows 11 build 26300), so the end of a passthrough
/// cannot be found and the splitter would hide the pane's later output; there
/// the output goes to vt1k unsplit, as it would without passthrough, and a
/// DECRQSS goes unanswered there.
/// Microsoft's newer ConPTY keeps the terminator, and portable-pty loads it
/// when its `conpty.dll` (with the `OpenConsole.exe` it starts) sits beside
/// the program, which is how tmxr's Windows release ships it.
pub fn passthrough_supported() -> bool {
    #[cfg(windows)]
    {
        static BUNDLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *BUNDLED.get_or_init(bundled_conpty)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Whether Microsoft's ConPTY sits beside this program.
#[cfg(windows)]
fn bundled_conpty() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
        .is_some_and(|dir| {
            dir.join("conpty.dll").is_file() && dir.join("OpenConsole.exe").is_file()
        })
}

/// What [`Emulator::reset`] feeds the parser: CAN, then SGR reset, the
/// full scroll region, application cursor keys, origin, insert, the mouse
/// modes, focus reports, the cursor's blinking and bracketed paste off, the
/// numeric keypad, the cursor shown and not very visible, wrapping on, and
/// the screen cleared with the cursor home.
const RESET: &[u8] = b"\x18\x1b[0m\x1b[r\x1b[?1l\x1b[?6l\x1b[4l\x1b[?1000l\x1b[?1005l\x1b[?1006l\x1b[?1004l\x1b[?12l\x1b[?2004l\x1b>\x1b[?25h\x1b[34h\x1b[?7h\x1b[H\x1b[2J";

/// A query a program made that the server answers ([`Emulator::take_queries`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    /// `OSC 10`, `11` or `12` `; ?` (`which`): the default foreground,
    /// background or the cursor's colour; `bel` where it ended in a BEL, as
    /// its answer must.
    Colour { which: u8, bel: bool },
    /// `CSI ? 996 n`: the color scheme.
    Theme,
    /// `OSC 4 ; index ; ?` for an entry the program has not set: the outer
    /// terminal has it.
    Palette { index: u8, bel: bool },
}

/// One pane's emulator.
pub struct Emulator {
    parser: vt1k::Parser<Hooks>,
    dcs: DcsSplitter,
    /// tmux passthrough payloads (`ESC P tmux; … ESC \`) waiting to be
    /// forwarded to the outer terminal.
    passthrough: Vec<(Vec<u8>, (u16, u16))>,
    /// The last window name a program asked for (`ESC k … ESC \`) since
    /// the last [`Emulator::take_rename`].
    rename: Option<Vec<u8>>,
    /// [`passthrough_supported`], read once.
    split: bool,
    /// The full resets, colour OSCs and OSC 52, split from the program's
    /// output.
    modes: ModeSplitter,
    /// The 256 colours' entries the program set (OSC 4).
    palette: crate::palette::Palette,
    /// The history limit, for a fresh parser.
    scrollback: usize,
    /// Lines of history above the screen, counted whenever they can change
    /// ([`Emulator::count_history`]): a scrollbar reads it every frame.
    history: usize,
    /// When each line of history went into it, in seconds since the epoch,
    /// as tmux's grid line time; `times_from` is the first one's number (as
    /// [`Hooks::dropped`] counts lines). 0 for a line a rewrap made. Lines
    /// the screen took back from the history keep theirs past its end, as
    /// tmux's grid lines carry their time.
    times: std::collections::VecDeque<u64>,
    times_from: usize,
    /// The number of the line after the history's last when it was last
    /// counted: lines from there are new to it.
    history_end: usize,
}

impl Emulator {
    pub fn new(rows: u16, cols: u16, scrollback: usize) -> Self {
        let mut parser = vt1k::Parser::new_with_callbacks(
            dimension(rows),
            dimension(cols),
            scrollback,
            Hooks {
                holds_sync: true,
                ..Hooks::default()
            },
        );
        // A width change rewraps the lines, as tmux's reflow.
        parser.screen_mut().set_reflow(true);
        Self {
            parser,
            dcs: DcsSplitter::default(),
            passthrough: Vec::new(),
            rename: None,
            split: passthrough_supported(),
            modes: ModeSplitter::default(),
            palette: crate::palette::Palette::default(),
            scrollback,
            history: 0,
            times: std::collections::VecDeque::new(),
            times_from: 0,
            history_end: 0,
        }
    }

    /// Override whether this emulator splits tmux passthrough and DECRQSS
    /// sequences from output (defaults to [`passthrough_supported`]).
    ///
    /// Used for holder-backed panes so the holder's own bundled-ConPTY report
    /// decides passthrough and DECRQSS rather than the server's executable
    /// directory.
    pub fn set_passthrough_supported(&mut self, supported: bool) {
        self.split = supported;
        if !supported {
            self.dcs = DcsSplitter::default();
        }
    }

    /// Where the shell's input starts on the screen, as its last OSC 133
    /// prompt mark said: `None` without a mark, on the alternate screen, or
    /// once the history is full (lines then scroll away uncounted, and the
    /// mark's row is no longer known).
    pub fn input_start(&self) -> Option<(u16, u16)> {
        let mark = self.parser.callbacks().input_mark?;
        let now = self.history_size();
        if self.parser.screen().alternate_screen() || now >= self.scrollback {
            return None;
        }
        let row = input_mark_row(mark, now)?;
        Some((u16::try_from(row).ok()?, mark.2))
    }

    /// Lines of history above the screen (tmux's `#{history_size}`).
    pub fn history_size(&self) -> usize {
        self.history
    }

    /// The most lines of history kept (tmux's `#{history_limit}`).
    pub fn history_limit(&self) -> usize {
        self.scrollback
    }

    /// `resized` says a resize moved the lines, as tmux's screen_resize_y:
    /// it stamps none it pushes into the history, and the lines it takes
    /// back onto the screen keep their times. Otherwise lines the history
    /// lost are gone for good.
    fn count_history(&mut self, resized: bool) {
        self.history = self.parser.screen().scrollback_len();
        self.stamp_history(resized);
        // The input mark goes with its row, there once the normal screen
        // shows again.
        let screen = self.parser.screen();
        let mark = self.parser.callbacks().input_mark;
        if mark.is_some_and(|mark| input_mark_off_screen(mark, screen, self.history)) {
            self.parser.callbacks_mut().input_mark = None;
        }
    }

    /// Lines output scrolled into the history take the time now, as tmux's
    /// grid_scroll_history stamps them; lines it lost take theirs away.
    fn stamp_history(&mut self, resized: bool) {
        let dropped = self.parser.callbacks().dropped;
        while self.times_from < dropped && self.times.pop_front().is_some() {
            self.times_from += 1;
        }
        if self.times.is_empty() {
            self.times_from = dropped;
        }
        // The alternate screen has no history of its own: keep the normal
        // screen's times intact until it returns, as tmux does.
        if self.parser.screen().alternate_screen() {
            self.history_end = self.history_end.max(dropped);
            return;
        }
        let end = dropped + self.history;
        if end < self.history_end && !resized {
            self.times.truncate(end.saturating_sub(self.times_from));
        }
        let fresh = self.history_end.max(self.times_from)..end;
        self.history_end = end;
        if fresh.is_empty() {
            return;
        }
        if self.times.len() < end - self.times_from {
            self.times.resize(end - self.times_from, 0);
        }
        if resized {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for line in fresh {
            self.times[line - self.times_from] = now;
        }
    }

    /// When line `line` of the history (the oldest 0) went into it, in
    /// seconds since the epoch (tmux's `#{top_line_time}` for a view
    /// starting there); 0 for one a rewrap made, and for a line of the
    /// screen unless the screen took it back from the history.
    pub fn line_time(&self, line: usize) -> u64 {
        if self.parser.screen().alternate_screen() {
            return 0;
        }
        let number = self.parser.callbacks().dropped + line;
        number
            .checked_sub(self.times_from)
            .and_then(|i| self.times.get(i).copied())
            .unwrap_or(0)
    }

    /// Drop the history above the screen (tmux's `clear-history`), keeping
    /// the screen, cursor and modes.
    pub fn clear_history(&mut self) {
        let lost = self.parser.screen().scrollback_len();
        self.parser.callbacks_mut().dropped += lost;
        self.parser.screen_mut().clear_scrollback();
        self.count_history(false);
    }

    /// The lines of the history and screen, the oldest 0, that the shell
    /// marked as starting a prompt (OSC 133 A), or with `output` an
    /// output (C): what copy mode's `next-prompt` / `previous-prompt` move
    /// between. Marks on lines the history has lost are dropped here.
    pub fn prompt_lines(&mut self, output: bool) -> Vec<usize> {
        let screen = self.parser.screen();
        let lines = screen.scrollback_len() + usize::from(screen_size(screen).0);
        let hooks = self.parser.callbacks_mut();
        let dropped = hooks.dropped;
        for marks in [&mut hooks.prompts, &mut hooks.outputs] {
            *marks = marks.split_off(&dropped);
        }
        let marks = if output {
            &hooks.outputs
        } else {
            &hooks.prompts
        };
        marks
            .range(dropped..dropped + lines)
            .map(|l| l - dropped)
            .collect()
    }

    /// Make the screen ready for a pane's next program, as tmux's
    /// screen_reinit for `respawn-pane`: the alternate screen left, then as
    /// [`Emulator::reset`]. The history stays.
    pub fn reinit(&mut self) {
        self.parser.process(b"\x1b[?1049l");
        self.reset();
    }

    /// Reset the terminal as tmux's input_reset and screen_write_reset
    /// (`send-keys -R`): any sequence half received is dropped, the cell
    /// attributes, scroll region and modes go back to the defaults (the
    /// cursor shown and wrapping on, nothing else), and the screen is
    /// cleared with the cursor at the top left. The history and the
    /// alternate screen stay, as tmux's.
    pub fn reset(&mut self) {
        self.dcs = DcsSplitter::default();
        self.modes.flush();
        self.parser.screen_mut().reset_tab_stops();
        // CAN ends whatever sequence is in progress, but vte acts on an OSC
        // it cuts off: what that could change is put back, as tmux's
        // input_clear drops the sequence.
        let hooks = self.parser.callbacks();
        let (title, cwd, mark) = (hooks.title.clone(), hooks.cwd.clone(), hooks.input_mark);
        self.parser.process(RESET);
        let hooks = self.parser.callbacks_mut();
        hooks.title = title;
        hooks.cwd = cwd;
        hooks.input_mark = mark;
        // Both screens' keys go plain, the one not showing as well.
        hooks.kitty_flags = Default::default();
        // tmux's screen_write_reset sets the modes afresh, the hold's too.
        hooks.hold = None;
        self.reset_keys();
        self.count_history(false);
    }

    /// The `extended-keys` option, for the output that follows: `off`
    /// ignores a program's request for extended keys, as tmux's.
    pub fn set_extended_keys(&mut self, option: ExtendedKeys) {
        self.parser.callbacks_mut().extended_keys = option;
    }

    /// The `kitty-keys` option: `off` drops the flags the program pushed,
    /// on both screens, and ignores its pushes, pops, sets and queries from
    /// now on. Dropped rather than kept for `on` again: with its pops
    /// ignored, a program could no longer take back what it pushed, and the
    /// next one in the pane (the shell it exits to) would get keys it
    /// cannot read.
    pub fn set_kitty_keys(&mut self, on: bool) {
        let hooks = self.parser.callbacks_mut();
        hooks.kitty_off = !on;
        if !on {
            hooks.kitty_flags = Default::default();
        }
    }

    /// The `cursor-style` option as DECSCUSR's `Ps`, for the output that
    /// follows: the cursor's shape the program is told of while it has set
    /// none.
    pub fn set_cursor_style_option(&mut self, ps: u8) {
        self.parser.callbacks_mut().cursor_style_option = ps;
    }

    /// Set the per-cell pixel dimensions reported for `CSI 14 t` and
    /// `CSI 16 t`, matching tmux's `wp->xpixel` / `wp->ypixel`.
    pub fn set_cell_pixel_size(&mut self, xpixel: u16, ypixel: u16) {
        let hooks = self.parser.callbacks_mut();
        hooks.cell_xpixel = xpixel;
        hooks.cell_ypixel = ypixel;
    }

    /// The per-cell pixel dimensions `(xpixel, ypixel)`.
    pub fn cell_pixel_size(&self) -> (u16, u16) {
        let hooks = self.parser.callbacks();
        (hooks.cell_xpixel, hooks.cell_ypixel)
    }

    /// The extended-keys level a new or reset screen starts at, as tmux's
    /// screen_write_reset: 1 under `extended-keys always`, else none.
    pub fn reset_keys(&mut self) {
        let hooks = self.parser.callbacks_mut();
        hooks.modify_other_keys = u8::from(hooks.extended_keys == ExtendedKeys::Always);
        hooks.asked_keys = 0;
    }

    /// Whether the program may switch to the alternate screen (tmux's
    /// `alternate-screen`).
    pub fn set_alternate_screen(&mut self, allowed: bool) {
        self.parser.screen_mut().set_alternate_allowed(allowed);
    }

    /// Parse program text, the colours it sets or asks for kept here.
    fn feed(&mut self, text: &[u8]) {
        for piece in self.modes.split(text) {
            match piece {
                Piece::Text(text) => self.parser.process(&text),
                Piece::Reset => {
                    // tmux's full reset clears the program's colours; its
                    // cursor colour is kept.
                    let hooks = self.parser.callbacks_mut();
                    (hooks.palette_fg, hooks.palette_bg) = (None, None);
                    self.palette.clear();
                    // The new screen's lines are none the history had.
                    let history = self.history_end.saturating_sub(self.times_from);
                    self.times.truncate(history);
                    self.parser.process(b"\x1bc");
                    // Keys go plain again on both screens, as tmux's
                    // screen_write_reset and kitty's full reset have them,
                    // and the redraw is held no more.
                    let hooks = self.parser.callbacks_mut();
                    hooks.kitty_flags = Default::default();
                    hooks.hold = None;
                    self.reset_keys();
                }
                Piece::ColourQuery { which, bel } => {
                    let hooks = self.parser.callbacks_mut();
                    hooks
                        .queries
                        .push((hooks.replies.len(), Query::Colour { which, bel }));
                }
                Piece::Palette { osc, body, bel } => self.palette_osc(osc, &body, bel),
            }
        }
        let copies = self.modes.take_clipboard();
        self.parser.callbacks_mut().clipboard.extend(copies);
    }

    /// The columns with a tab stop, counted from 0 (`#{pane_tabs}`).
    pub fn tab_stops(&self) -> impl Iterator<Item = u16> + '_ {
        self.parser.screen().tab_stops()
    }

    /// The scroll region's top and bottom rows, counted from 0
    /// (`#{scroll_region_upper}`, `#{scroll_region_lower}`).
    pub fn scroll_region(&self) -> (u16, u16) {
        self.parser.screen().scroll_region()
    }

    /// Whether the program set the UTF-8 mouse encoding (1005), set or not
    /// beside SGR, as tmux's MODE_MOUSE_UTF8.
    pub fn mouse_utf8(&self) -> bool {
        self.parser.screen().mouse_utf8()
    }

    /// Feed program output. Returns bytes that must be written back to the
    /// program (answers to queries such as cursor-position reports).
    pub fn process(&mut self, bytes: &[u8]) -> Vec<u8> {
        // Their places are in the replies the last call returned.
        self.parser.callbacks_mut().queries.clear();
        let alternate = self.parser.screen().alternate_screen();
        if self.split {
            let split = self.dcs.split(bytes);
            // The text before each string is parsed first: a payload takes
            // the cursor where it was printed, a request is answered from
            // the screen then.
            let mut done = 0;
            for (at, string) in split.strings {
                self.feed(&split.text[done..at]);
                done = at;
                match string {
                    Dcs::Passthrough(payload) => {
                        let cursor = self.parser.screen().cursor_position();
                        self.passthrough.push((payload, cursor));
                    }
                    Dcs::Decrqss(setting) => {
                        let answer = self
                            .parser
                            .callbacks()
                            .decrqss(self.parser.screen(), &setting);
                        self.parser.callbacks_mut().replies.extend(answer);
                    }
                }
            }
            self.feed(&split.text[done..]);
            if split.rename.is_some() {
                self.rename = split.rename;
            }
        } else {
            self.feed(bytes);
        }
        // Switching screens redraws the pane whole, which ends a hold, as
        // tmux's redraw_draw stops one for a pane it redraws.
        if self.parser.screen().alternate_screen() != alternate {
            self.end_sync();
        }
        // Leaving the alternate screen reflows a normal screen resized
        // under it.
        self.follow_reflow();
        self.count_history(false);
        std::mem::take(&mut self.parser.callbacks_mut().replies)
    }

    pub fn screen(&self) -> &vt1k::Screen {
        self.parser.screen()
    }

    /// What the pane shows: the screen, or while its program holds the
    /// redraw (synchronized output) the frame it holds.
    pub fn shown(&self) -> Shown<'_> {
        match &self.parser.callbacks().hold {
            Some(hold) => Shown::Held(&hold.frame),
            None => Shown::Live(self),
        }
    }

    /// When the program's hold on the redraw ends if no `CSI ? 2026 l`
    /// ends it first.
    pub fn sync_until(&self) -> Option<std::time::Instant> {
        self.parser.callbacks().hold.as_ref().map(|h| h.until)
    }

    /// End the program's hold on the redraw, as its time running out does
    /// (tmux's screen_write_sync_callback). Returns whether it held one.
    pub fn end_sync(&mut self) -> bool {
        self.parser.callbacks_mut().hold.take().is_some()
    }

    /// Whether a program's synchronized output holds what the screen
    /// shows: a window pane's does, a popup's not, as tmux's popup has no
    /// pane for screen_write_start_sync to hold (and DECRQM says reset).
    pub fn set_holds_sync(&mut self, holds: bool) {
        self.parser.callbacks_mut().holds_sync = holds;
        if !holds {
            self.end_sync();
        }
    }

    /// For moving the scrollback view; [`Emulator::resize`] resizes, so
    /// the history stays counted.
    pub fn screen_mut(&mut self) -> &mut vt1k::Screen {
        self.parser.screen_mut()
    }

    /// Resize the screen, as tmux 3.6's `screen_resize_y` on the main
    /// screen: fewer rows take the rows below the cursor first, then push
    /// rows off the top into the history; more rows take rows back from the
    /// history first, then come in blank at the bottom. (tmux takes back only
    /// rows scrolled since the screen was last cleared, vt1k any it has.)
    pub fn resize(&mut self, rows: u16, cols: u16) {
        // A new size ends a hold, as tmux's window_pane_resize.
        if screen_size(self.parser.screen()) != (dimension(rows).get(), dimension(cols).get()) {
            self.end_sync();
        }
        self.parser
            .screen_mut()
            .set_size(dimension(rows), dimension(cols));
        self.follow_reflow();
        self.count_history(true);
    }

    /// After a reflow, the line numbers the emulator keeps follow their
    /// lines: each prompt mark goes to its line's new number, those whose
    /// line fell off the history go, and the input mark goes (its column
    /// is not kept through a rewrap), as tmux's line flags move with their
    /// lines.
    fn follow_reflow(&mut self) {
        let Some(reflow) = self.parser.screen_mut().take_reflow() else {
            return;
        };
        let hooks = self.parser.callbacks_mut();
        let before = hooks.dropped;
        let after = before + reflow.dropped;
        let follow = |marks: &std::collections::BTreeSet<usize>| {
            marks
                .iter()
                .filter_map(|&mark| {
                    let line = (*reflow.lines.get(mark.checked_sub(before)?)?)?;
                    Some(after + line)
                })
                .collect()
        };
        hooks.prompts = follow(&hooks.prompts);
        hooks.outputs = follow(&hooks.outputs);
        hooks.dropped = after;
        hooks.input_mark = None;
        // A line's time goes with its first row, as tmux's grid_reflow moves
        // it: rows joined onto it keep its time, rows split off it have none.
        let history = self.parser.screen().scrollback_len();
        let mut times = std::collections::VecDeque::from(vec![0; history]);
        let mut last = None;
        for (i, &time) in self.times.iter().enumerate() {
            let line = (self.times_from + i)
                .checked_sub(before)
                .and_then(|old| reflow.lines.get(old).copied().flatten());
            if line != last
                && let Some(line) = line
            {
                if times.len() <= line {
                    times.resize(line + 1, 0);
                }
                times[line] = time;
            }
            last = line;
        }
        self.times = times;
        self.times_from = after;
        self.history_end = after + history;
    }

    /// Whether the program asked to be told of focus changes (mode 1004),
    /// as `CSI I` and `CSI O`.
    pub fn focus_reports(&self) -> bool {
        self.parser.screen().focus_reports()
    }

    /// Insert mode and autowrap as the program set them (`#{insert_flag}`,
    /// `#{wrap_flag}`).
    pub fn insert_and_wrap(&self) -> (bool, bool) {
        let screen = self.parser.screen();
        (screen.insert_mode(), screen.autowrap())
    }

    /// OSC 4 or 104 with `body`, as tmux's input_osc_4 / _104. An OSC 104
    /// with nothing after it unsets every entry and leaves the OSC 10 / 11
    /// colours, as tmux 3.6 shows it: its colour_palette_clear resets those
    /// too, but nothing marks the pane's style changed, so it goes on
    /// drawing and showing them.
    fn palette_osc(&mut self, osc: u16, body: &[u8], bel: bool) {
        let body = String::from_utf8_lossy(body);
        match osc {
            4 => {
                let end = if bel { "\x07" } else { "\x1b\\" };
                let hooks = self.parser.callbacks_mut();
                let mut unset = Vec::new();
                self.palette
                    .osc_4(&body, end, &mut hooks.replies, &mut unset);
                hooks.queries.extend(
                    unset
                        .into_iter()
                        .map(|(index, at)| (at, Query::Palette { index, bel })),
                );
            }
            _ if body.is_empty() => self.palette.clear(),
            _ => self.palette.osc_104(&body),
        }
    }

    /// The palette entries the program set (OSC 4).
    pub fn palette(&self) -> &crate::palette::Palette {
        &self.palette
    }

    /// The queries the program made in the last [`Emulator::process`] that
    /// the server answers, as their answers depend on options and clients,
    /// in order, each with where in the replies that call returned its
    /// answer goes: before the bytes from there on.
    pub fn take_queries(&mut self) -> Vec<(usize, Query)> {
        std::mem::take(&mut self.parser.callbacks_mut().queries)
    }

    /// Where the cursor was (row, column) when the program last switched to
    /// the alternate screen with `CSI ? 1049 h` (`#{alternate_saved_x}`,
    /// `#{alternate_saved_y}`), if it has.
    pub fn alternate_saved(&self) -> Option<(u16, u16)> {
        self.parser.screen().alternate_saved()
    }

    /// The cursor's colour the program set, as RGB (`#{cursor_colour}`).
    pub fn cursor_colour(&self) -> Option<u32> {
        self.parser.callbacks().cursor_colour
    }

    /// The default foreground and background the program set (OSC 10 /
    /// 11), as RGB.
    pub fn palette_colours(&self) -> (Option<u32>, Option<u32>) {
        let hooks = self.parser.callbacks();
        (hooks.palette_fg, hooks.palette_bg)
    }

    /// Whether the program made the cursor very visible
    /// (`#{cursor_very_visible}`).
    pub fn cursor_very_visible(&self) -> bool {
        self.parser.screen().cursor_very_visible()
    }

    /// Whether origin mode is on (`#{origin_flag}`).
    pub fn origin_mode(&self) -> bool {
        self.parser.screen().origin_mode()
    }

    /// Whether the cursor blinks, as the program last set it
    /// (`#{cursor_blinking}`).
    pub fn cursor_blinking(&self) -> bool {
        self.parser.screen().cursor_blinking()
    }

    /// The cursor shape the program asked for, as DECSCUSR's `Ps`: 0 (the
    /// terminal's own) until it asks.
    pub fn cursor_style(&self) -> u8 {
        self.parser.screen().cursor_style().decscusr()
    }

    pub fn title(&self) -> Option<&str> {
        self.parser.callbacks().title.as_deref()
    }

    /// Set the title as a program's OSC 0/2 would (`select-pane -T`).
    pub fn set_title(&mut self, title: String) {
        self.parser.callbacks_mut().title = Some(title);
    }

    /// Forget the title, as before any program set one.
    pub fn clear_title(&mut self) {
        self.parser.callbacks_mut().title = None;
    }

    pub fn cwd(&self) -> Option<&std::path::Path> {
        self.parser.callbacks().cwd.as_deref()
    }

    /// Whether the bell rang since the last call; clears the flag.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.parser.callbacks_mut().bell)
    }

    /// OSC 52 copies requested since the last call.
    pub fn take_clipboard(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.parser.callbacks_mut().clipboard)
    }

    /// tmux passthrough payloads received since the last call, each with the
    /// cursor (row, column) it was printed at.
    pub fn take_passthrough(&mut self) -> Vec<(Vec<u8>, (u16, u16))> {
        std::mem::take(&mut self.passthrough)
    }

    /// The window name a program last asked for with `ESC k … ESC \`, if
    /// any since the last call. Only where [`passthrough_supported`]: the
    /// same splitter finds both.
    pub fn take_rename(&mut self) -> Option<Vec<u8>> {
        self.rename.take()
    }

    /// OSC 133 `A`/`C`/`D` shell marks seen since the last call, in order.
    pub fn take_shell_marks(&mut self) -> Vec<ShellMark> {
        std::mem::take(&mut self.parser.callbacks_mut().shell_marks)
    }

    /// The kitty keyboard protocol flag stacks for the main and alternate
    /// screens (`(main, alt)`).
    pub fn kitty_flag_stacks(&self) -> (&[u8], &[u8]) {
        let h = self.parser.callbacks();
        (&h.kitty_flags[0], &h.kitty_flags[1])
    }

    /// The modes key encoding depends on.
    pub fn input_modes(&self) -> InputModes {
        let s = self.parser.screen();
        let h = self.parser.callbacks();
        InputModes {
            app_cursor: s.application_cursor(),
            bracketed_paste: s.bracketed_paste(),
            kitty_flags: h.kitty_top(s),
            modify_other_keys: h.modify_other_keys,
            asked_keys: h.asked_keys,
            conpty: crate::pty::CONPTY,
        }
    }
}

/// The path of a `file://host/path` URI, percent-decoded. On Windows a
/// `/C:/x` path loses its leading slash.
fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8(out).ok()?;
    let b = decoded.as_bytes();
    if cfg!(windows) && b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(PathBuf::from(&decoded[1..]));
    }
    Some(PathBuf::from(decoded))
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each line's text, the oldest of the history first.
    fn lines(emu: &Emulator) -> Vec<String> {
        let screen = emu.screen();
        (0..screen.scrollback_len() + 3)
            .map(|i| {
                screen
                    .line_cells(i)
                    .unwrap()
                    .iter()
                    .map(vt1k::Cell::contents)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn prompt_marks_follow_their_lines_as_the_history_drops_some() {
        let mut emu = Emulator::new(3, 20, 5);
        for i in 0..10 {
            emu.process(format!("\x1b]133;A\x07p{i}\r\n\x1b]133;C\x07o{i}\r\n").as_bytes());
        }
        let text = lines(&emu);
        for (output, first) in [(false, 'p'), (true, 'o')] {
            let marked = emu.prompt_lines(output);
            let expected: Vec<usize> = (0..text.len())
                .filter(|&i| text[i].starts_with(first))
                .collect();
            assert_eq!(marked, expected, "{first}: {text:?}");
        }
        assert!(text.iter().any(|l| l == "p9"), "{text:?}");
        // Clearing the history keeps the marks on the screen where they are.
        emu.clear_history();
        let text = lines(&emu);
        let marked = emu.prompt_lines(false);
        assert!(
            marked.iter().all(|&i| text[i].starts_with('p')),
            "{marked:?} {text:?}"
        );
    }

    #[test]
    fn cursor_colour_and_very_visible_are_kept_as_tmuxs() {
        let mut e = Emulator::new(6, 20, 0);
        assert_eq!((e.cursor_colour(), e.cursor_very_visible()), (None, false));
        e.process(b"\x1b]12;rgb:12/34/56\x07\x1b[4;34l");
        assert_eq!(e.cursor_colour(), Some(0x123456));
        assert!(e.cursor_very_visible());
        e.process(b"\x1b]12;bogus\x07\x1b[34h");
        assert_eq!(e.cursor_colour(), Some(0x123456), "an unread colour");
        assert!(!e.cursor_very_visible());
        e.process(b"\x1b[34l\x1bc");
        assert_eq!(e.cursor_colour(), Some(0x123456), "a reset keeps it");
        assert!(!e.cursor_very_visible(), "a reset ends it");
        e.process(b"\x1b]112\x07");
        assert_eq!(e.cursor_colour(), None);
    }

    #[test]
    fn default_colours_set_by_the_program_are_kept() {
        let mut e = Emulator::new(6, 20, 0);
        e.process(b"\x1b]10;#102030\x07\x1b]11;rgb:aa/bb/cc\x1b\\\x1b]11;bogus\x07");
        assert_eq!(e.palette_colours(), (Some(0x102030), Some(0xaabbcc)));
        e.process(b"\x1b]110\x07");
        assert_eq!(e.palette_colours(), (None, Some(0xaabbcc)));
        e.process(b"\x1bc");
        assert_eq!(
            e.palette_colours(),
            (None, None),
            "a full reset clears them"
        );
    }

    #[test]
    fn history_lines_keep_when_they_went_in() {
        let mut e = Emulator::new(2, 10, 100);
        e.process(b"0123456789\r\nb\r\nc");
        assert_eq!(e.history_size(), 1);
        let went_in = e.line_time(0);
        assert!(went_in > 0);
        assert_eq!(e.line_time(1), 0, "a line of the screen");
        // Narrowed, the line rewraps into two rows of history: its first
        // keeps the time, the row the rewrap made has none, as tmux's.
        e.resize(2, 5);
        assert_eq!(e.history_size(), 2);
        assert_eq!((e.line_time(0), e.line_time(1)), (went_in, 0));
        // Widened again, the rows join and the line keeps its time.
        e.resize(2, 10);
        assert_eq!(e.history_size(), 1);
        assert_eq!(e.line_time(0), went_in);
        // Lines the history loses past its limit take their times away.
        let mut e = Emulator::new(2, 10, 3);
        for _ in 0..10 {
            e.process(b"x\r\n");
        }
        assert_eq!(e.history_size(), 3);
        assert!((0..3).all(|l| e.line_time(l) > 0));
        assert_eq!(e.line_time(3), 0);
    }

    #[test]
    fn the_alternate_screen_keeps_history_times() {
        let mut e = Emulator::new(2, 10, 100);
        e.process(b"a\r\nb\r\nc\r\nd");
        assert_eq!(e.history_size(), 2);
        // Pin distinct timestamps so any re-stamp with `now` is caught immediately.
        e.times = std::collections::VecDeque::from([1, 2]);
        assert_eq!((e.line_time(0), e.line_time(1)), (1, 2));

        // Entering the alternate screen hides history without wiping its times.
        e.process(b"\x1b[?1049hvim\r\nmore");
        assert!(e.screen().alternate_screen());
        assert_eq!(e.history_size(), 0);
        assert_eq!(e.line_time(0), 0);

        // Snapshotting while on the alternate screen preserves them too.
        let mut reloaded = Emulator::from_snapshot(&e.snapshot().unwrap()).unwrap();
        assert!(reloaded.screen().alternate_screen());
        assert_eq!(reloaded.line_time(0), 0);

        // Leaving the alternate screen restores the normal screen's timestamps.
        e.process(b"\x1b[?1049l");
        assert!(!e.screen().alternate_screen());
        assert_eq!(e.history_size(), 2);
        assert_eq!((e.line_time(0), e.line_time(1)), (1, 2));
        assert_eq!(e.line_time(2), 0);

        reloaded.process(b"\x1b[?1049l");
        assert_eq!(reloaded.history_size(), 2);
        assert_eq!((reloaded.line_time(0), reloaded.line_time(1)), (1, 2));
    }

    #[test]
    fn a_shrink_stamps_no_line_it_pushes_into_the_history() {
        let mut e = Emulator::new(3, 10, 100);
        e.process(b"a\r\nb\r\nc");
        e.resize(2, 10);
        assert_eq!(e.history_size(), 1);
        assert_eq!(e.line_time(0), 0, "as tmux's screen_resize_y");
        // Taken back and pushed again, a stamped line keeps its time.
        e.process(b"\r\nd");
        let went_in = e.line_time(1);
        assert!(went_in > 0);
        e.resize(3, 10);
        e.resize(2, 10);
        assert_eq!((e.line_time(0), e.line_time(1)), (0, went_in));
    }

    #[test]
    fn a_line_the_screen_takes_back_keeps_its_time() {
        let mut e = Emulator::new(2, 10, 100);
        e.process(b"a\r\nb\r\nc\r\nd");
        assert_eq!(e.history_size(), 2);
        let went_in = e.line_time(1);
        assert!(went_in > 0);
        // Taller, the screen takes `b` back from the history; it keeps its
        // time, as tmux's grid line does.
        e.resize(3, 10);
        assert_eq!(e.history_size(), 1);
        assert_eq!((e.line_time(1), e.line_time(2)), (went_in, 0));
        // Through a rewrap too.
        e.resize(3, 5);
        assert_eq!(e.line_time(1), went_in);
        // Back in the history it is stamped again, and it was not stamped
        // twice before: the history's newest line is still `b`.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        e.process(b"\r\ne");
        assert_eq!(e.history_size(), 2);
        assert!(e.line_time(1) > went_in);
        assert_eq!(e.line_time(2), 0);
        // A full reset's new screen has none of the lines it took back.
        let mut e = Emulator::new(2, 10, 100);
        e.process(b"a\r\nb\r\nc");
        e.resize(3, 10);
        assert!(e.line_time(0) > 0);
        e.process(b"\x1bc");
        assert_eq!((0..3).map(|l| e.line_time(l)).max(), Some(0));
        // Nor of the history it drops.
        e.process(b"a\r\nb\r\nc\r\nd\r\ne");
        assert_eq!(e.history_size(), 2);
        e.process(b"\x1bc");
        assert_eq!((0..3).map(|l| e.line_time(l)).max(), Some(0));
    }

    #[test]
    fn a_prompt_mark_follows_its_line_through_a_reflow() {
        let mut e = Emulator::new(3, 10, 10);
        e.process(b"0123456789abcdefghij\r\n\x1b]133;A\x07$ ");
        assert_eq!(e.prompt_lines(false), [2]);
        // Wider, the wrapped line takes one row: the prompt is on the next.
        e.resize(3, 20);
        assert_eq!(e.prompt_lines(false), [1]);
        assert_eq!(e.screen().contents(), "0123456789abcdefghij\n$ ");
    }

    #[test]
    fn the_cursor_1049_saved_is_kept_as_tmuxs() {
        let mut e = Emulator::new(6, 20, 0);
        assert_eq!(e.alternate_saved(), None);
        e.process(b"ab\r\ncde\x1b[?1049h\x1b[4;7Hx");
        assert_eq!(e.alternate_saved(), Some((1, 3)));
        // Not moved by a switch while on the alternate screen, nor by 47 or
        // 1047, and kept after the switch back.
        e.process(b"\x1b[?1049h\x1b[?1049l\x1b[H\x1b[?47h\x1b[?47l\x1b[?1047h");
        assert_eq!(e.alternate_saved(), Some((1, 3)));
        e.process(b"\x1b[?1047l\x1bc");
        assert_eq!(e.alternate_saved(), Some((1, 3)), "a full reset keeps it");
    }

    #[test]
    fn origin_mode_is_kept_and_still_moves_the_cursor() {
        let mut e = Emulator::new(5, 10, 0);
        assert!(!e.origin_mode());
        // A scroll region from row 2, origin mode on: row 1 is its top.
        e.process(b"\x1b[2;4r\x1b[?6h\x1b[1;1H");
        assert!(e.origin_mode());
        assert_eq!(e.screen().cursor_position(), (1, 0), "vt1k still has it");
        e.process(b"\x1b[?6l");
        assert!(!e.origin_mode());
        e.process(b"\x1b[?6h\x1bc");
        assert!(!e.origin_mode(), "a full reset clears it");
    }

    #[test]
    fn insert_and_wrap_modes_are_kept() {
        let mut e = Emulator::new(4, 20, 0);
        assert_eq!(e.insert_and_wrap(), (false, true));
        e.process(b"\x1b[4h\x1b[?7l");
        assert_eq!(e.insert_and_wrap(), (true, false));
        // With another mode in the same sequence.
        e.process(b"\x1b[?1004;7h\x1b[4l");
        assert_eq!(e.insert_and_wrap(), (false, true));
        assert!(e.focus_reports());
        e.process(b"\x1b[4h\x1b[?7l");
        e.reset();
        assert_eq!(e.insert_and_wrap(), (false, true));
    }

    #[test]
    fn reset_clears_the_screen_and_modes_but_keeps_the_history() {
        let mut emu = Emulator::new(3, 20, 100);
        let lines: String = (0..10).map(|i| format!("line{i}\r\n")).collect();
        emu.process(lines.as_bytes());
        let history = emu.history_size();
        assert!(history > 0);
        // Modes on, then an OSC cut off before its end.
        emu.process(b"\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[?25l\x1b[2;3r\x1b]0;half");
        emu.reset();
        let s = emu.screen();
        assert!(!s.application_cursor() && !s.bracketed_paste() && !s.hide_cursor());
        assert!(!emu.focus_reports());
        assert_eq!(s.cursor_position(), (0, 0));
        assert_eq!(s.contents().trim(), "");
        assert_eq!(emu.history_size(), history);
        // The OSC was dropped: this text is printed, not taken as its title.
        emu.process(b"after");
        assert_eq!(emu.screen().contents().trim(), "after");
        assert_eq!(emu.title(), None);
    }

    #[test]
    fn the_alternate_screen_keeps_the_cursor_as_tmuxs() {
        let rows = |emu: &Emulator| {
            let s = emu.screen();
            (s.alternate_screen(), s.cursor_position(), s.contents())
        };
        // 1049 keeps the cursor going on and puts it back coming off.
        let mut emu = Emulator::new(4, 20, 100);
        emu.process(b"main\r\n\x1b[?1049halt");
        assert_eq!(rows(&emu), (true, (1, 3), "\nalt".to_owned()));
        emu.process(b"\r\nmore\x1b[?1049l");
        assert_eq!(rows(&emu), (false, (1, 0), "main".to_owned()));
        // 1047, which vt1k ignores, switches and clears as 47 does; going
        // off, both keep the cursor where it got to.
        for mode in ["1047", "47"] {
            let mut emu = Emulator::new(4, 20, 100);
            emu.process(format!("main\r\n\x1b[?{mode}hx").as_bytes());
            assert_eq!(rows(&emu), (true, (1, 1), "\nx".to_owned()), "{mode}");
            emu.process(format!("\r\ny\x1b[?{mode}lz").as_bytes());
            assert_eq!(
                rows(&emu),
                (false, (2, 2), "main\n\n z".to_owned()),
                "{mode}"
            );
            // Switched on again, the alternate screen starts clear.
            emu.process(format!("\x1b[?{mode}h").as_bytes());
            assert_eq!(emu.screen().contents(), "", "{mode}");
        }
        // Already there, switching on changes nothing.
        let mut emu = Emulator::new(4, 20, 100);
        emu.process(b"\x1b[?1049hab\x1b[?1049h");
        assert_eq!(rows(&emu), (true, (0, 2), "ab".to_owned()));
    }

    #[test]
    fn clearing_history_keeps_the_screen() {
        let mut emu = Emulator::new(3, 20, 100);
        let lines: String = (0..10).map(|i| format!("line{i}\r\n")).collect();
        emu.process(lines.as_bytes());
        emu.process(b"\x1b[1mbold");
        let history = |emu: &mut Emulator| {
            emu.screen_mut().set_scrollback(usize::MAX);
            let n = emu.screen().scrollback();
            emu.screen_mut().set_scrollback(0);
            n
        };
        assert!(history(&mut emu) > 0);
        assert_eq!(emu.history_size(), history(&mut emu));
        let (screen, cursor) = (emu.screen().contents(), emu.screen().cursor_position());
        emu.clear_history();
        assert_eq!(history(&mut emu), 0);
        assert_eq!(emu.history_size(), 0);
        assert_eq!(emu.screen().contents(), screen);
        assert_eq!(emu.screen().cursor_position(), cursor);
        assert!(emu.screen().cell(2, 0).unwrap().bold(), "attributes kept");
        // New output still scrolls into a history again.
        emu.process(b"\r\nmore\r\nlines\r\n");
        assert!(history(&mut emu) > 0);
    }

    #[test]
    fn cursor_position_and_device_attribute_queries_are_answered() {
        let mut e = Emulator::new(24, 80, 0);
        assert_eq!(e.process(b"ab\x1b[6n"), b"\x1b[1;3R");
        assert_eq!(e.process(b"\x1b[c"), b"\x1b[?1;2c");
        assert_eq!(e.process(b"\x1b[5n"), b"\x1b[0n");
        assert!(e.process(b"plain text").is_empty());
    }

    #[test]
    fn xtversion_names_tmxr_and_its_version() {
        let mut e = Emulator::new(24, 80, 0);
        let answer = format!("\x1bP>|tmxr {}\x1b\\", env!("CARGO_PKG_VERSION"));
        assert_eq!(e.process(b"\x1b[>q"), answer.as_bytes());
        assert_eq!(e.process(b"\x1b[>0q"), answer.as_bytes());
        assert!(e.process(b"\x1b[>1q").is_empty());
    }

    /// DECRQM's answers as tmux 3.8 gave them, each mode set and reset.
    #[test]
    fn mode_queries_report_the_modes_state() {
        let mut e = Emulator::new(24, 80, 0);
        let ask = |e: &mut Emulator, modes: &[u16]| {
            let asks: String = modes.iter().map(|m| format!("\x1b[?{m}$p")).collect();
            String::from_utf8(e.process(asks.as_bytes())).unwrap()
        };
        let modes = [
            1, 6, 7, 12, 25, 1049, 1000, 1002, 1003, 1004, 1005, 1006, 2004, 2031,
        ];
        assert_eq!(
            ask(&mut e, &modes),
            "\x1b[?1;2$y\x1b[?6;2$y\x1b[?7;1$y\x1b[?12;2$y\x1b[?25;1$y\x1b[?1049;2$y\
             \x1b[?1000;2$y\x1b[?1002;2$y\x1b[?1003;2$y\x1b[?1004;2$y\x1b[?1005;2$y\
             \x1b[?1006;2$y\x1b[?2004;2$y\x1b[?2031;2$y"
        );
        e.process(b"\x1b[?1;6;12;1049;1000;1004;1005;1006;2004;2031h\x1b[?7;25l");
        assert_eq!(
            ask(&mut e, &modes),
            "\x1b[?1;1$y\x1b[?6;1$y\x1b[?7;2$y\x1b[?12;1$y\x1b[?25;2$y\x1b[?1049;1$y\
             \x1b[?1000;1$y\x1b[?1002;2$y\x1b[?1003;2$y\x1b[?1004;1$y\x1b[?1005;1$y\
             \x1b[?1006;1$y\x1b[?2004;1$y\x1b[?2031;2$y"
        );
        e.process(b"\x1b[?1002h");
        assert_eq!(ask(&mut e, &[1000, 1002]), "\x1b[?1000;2$y\x1b[?1002;1$y");
        e.process(b"\x1b[?1003h");
        assert_eq!(ask(&mut e, &[1002, 1003]), "\x1b[?1002;2$y\x1b[?1003;1$y");
        // Synchronized output, set and reset.
        assert_eq!(ask(&mut e, &[2026]), "\x1b[?2026;2$y");
        e.process(b"\x1b[?2026h");
        assert_eq!(ask(&mut e, &[2026]), "\x1b[?2026;1$y");
        e.process(b"\x1b[?2026l");
        assert_eq!(ask(&mut e, &[2026]), "\x1b[?2026;2$y");
        // 132 columns are never on; a mode not known is not recognised; no
        // mode, no answer.
        assert_eq!(ask(&mut e, &[3, 9999]), "\x1b[?3;4$y\x1b[?9999;0$y");
        assert!(e.process(b"\x1b[?$p\x1b[?0$p").is_empty());
        // ANSI modes: insert mode the one known.
        assert_eq!(e.process(b"\x1b[4$p\x1b[20$p"), b"\x1b[4;2$y\x1b[20;0$y");
        e.process(b"\x1b[4h");
        assert_eq!(e.process(b"\x1b[4$p"), b"\x1b[4;1$y");
        assert!(e.process(b"\x1b[$p").is_empty());
    }

    /// Mode 12 and DECRQSS tell the program's cursor, else the
    /// `cursor-style` option's, as tmux 3.8 answered.
    #[test]
    fn cursor_queries_report_the_shape_and_blinking() {
        let mut e = Emulator::new(24, 80, 0);
        e.split = true;
        let decrqss = b"\x1bP$q q\x1b\\";
        assert_eq!(e.process(decrqss), b"\x1bP1$r q0 q\x1b\\");
        e.set_cursor_style_option(3);
        assert_eq!(e.process(decrqss), b"\x1bP1$r q3 q\x1b\\");
        assert_eq!(e.process(b"\x1b[?12$p"), b"\x1b[?12;1$y");
        // The program's shape, and its blinking apart from it.
        e.process(b"\x1b[6 q");
        assert_eq!(e.process(decrqss), b"\x1bP1$r q6 q\x1b\\");
        assert_eq!(e.process(b"\x1b[?12$p"), b"\x1b[?12;2$y");
        e.process(b"\x1b[?12h");
        assert_eq!(e.process(decrqss), b"\x1bP1$r q5 q\x1b\\");
        e.process(b"\x1b[1 q\x1b[?12l");
        assert_eq!(e.process(decrqss), b"\x1bP1$r q2 q\x1b\\");
        e.process(b"\x1b[4 q");
        assert_eq!(e.process(decrqss), b"\x1bP1$r q4 q\x1b\\");
        // Any other setting is not one tmux reports.
        assert_eq!(e.process(b"\x1bP$qm\x1b\\"), b"\x1bP0$r\x1b\\");
        // In order with the other answers.
        assert_eq!(
            e.process(b"\x1b[5n\x1bP$q q\x1b\\\x1b[c"),
            b"\x1b[0n\x1bP1$r q4 q\x1b\\\x1b[?1;2c"
        );
    }

    #[test]
    fn shrinking_keeps_the_cursor_row_as_tmux_does() {
        let row = |e: &Emulator, r: u16| e.screen().contents_between(r, 0, r, 20);
        // The cursor on the last row: the top row goes into the history.
        let mut e = Emulator::new(4, 20, 100);
        e.process(b"one\r\ntwo\r\nthree\r\n$ ");
        e.resize(3, 20);
        assert_eq!(e.history_size(), 1);
        assert_eq!((row(&e, 0), row(&e, 2)), ("two".into(), "$ ".into()));
        assert_eq!(e.screen().cursor_position(), (2, 2));
        // Blank rows under the cursor go first, the history untouched.
        let mut e = Emulator::new(4, 20, 100);
        e.process(b"one\r\n$ ");
        e.resize(2, 20);
        assert_eq!(e.history_size(), 0);
        assert_eq!((row(&e, 0), row(&e, 1)), ("one".into(), "$ ".into()));
        assert_eq!(e.screen().cursor_position(), (1, 2));
    }

    #[test]
    fn growing_takes_back_the_rows_a_shrink_pushed_as_tmux_does() {
        let row = |e: &Emulator, r: u16| e.screen().contents_between(r, 0, r, 20);
        let mut e = Emulator::new(4, 20, 100);
        e.process(b"one\r\ntwo\r\nthree\r\n$ ");
        e.resize(2, 20);
        assert_eq!(e.history_size(), 2);
        e.resize(4, 20);
        assert_eq!(e.history_size(), 0);
        assert_eq!(
            (0..4).map(|r| row(&e, r)).collect::<Vec<_>>(),
            ["one", "two", "three", "$ "]
        );
        assert_eq!(e.screen().cursor_position(), (3, 2));
    }

    #[test]
    fn one_row_wraps_without_a_panic() {
        // vt100 0.16 panicked here, taking the server with it.
        let mut e = Emulator::new(1, 5, 100);
        e.process(b"abcdefgh");
        assert_eq!(e.screen().contents(), "fgh");
        assert_eq!(e.history_size(), 1);
    }

    #[test]
    fn csis_vt1k_lacks_draw_as_tmuxs() {
        // Each row as tmux 3.8 drew the same output in a 20-column pane.
        let mut e = Emulator::new(8, 20, 0);
        e.process(b"\x1b[1;18Hx\x1b[9b");
        e.process(b"\x1b[2;1H12345678901234567890\x1b[ZC");
        e.process(b"\x1b[3;1Hab\x1b[5Zq");
        e.process(b"\x1b[4;3fhvp\x1b[f@");
        e.process(b"\x1b[5;1Hbq\x1b[6`Y");
        e.process(b"\x1b[6;1Hsave\x1b[s\x1b[8;1Hmid\x1b[uR");
        let row = |r: u16| e.screen().contents_between(r, 0, r, 20);
        assert_eq!(row(0), "@                xxx");
        assert_eq!(row(1), "1234567890123456C890");
        assert_eq!(row(2), "qb");
        assert_eq!(row(3), "  hvp");
        assert_eq!(row(4), "bq   Y");
        assert_eq!(row(5), "saveR");
        assert_eq!(row(7), "mid");
    }

    #[test]
    fn passthrough_keeps_the_cursor_it_was_printed_at() {
        let mut e = Emulator::new(4, 20, 0);
        e.split = true;
        e.process(b"ab\r\ncd\x1bPtmux;\x1b\x1b]1;x\x07\x1b\\ef");
        assert_eq!(
            e.take_passthrough(),
            vec![(b"\x1b]1;x\x07".to_vec(), (1, 2))]
        );
        assert_eq!(e.screen().cursor_position(), (1, 4), "the rest parsed too");
    }

    #[test]
    fn prompt_marks_say_where_the_input_starts() {
        let mut e = Emulator::new(3, 20, 100);
        assert_eq!(e.input_start(), None);
        e.process(b"PS> \x1b]133;B\x07echo hi");
        assert_eq!(e.input_start(), Some((0, 4)));
        // The command runs: no input any more.
        e.process(b"\x1b]133;C\x07\r\nhi\r\n");
        assert_eq!(e.input_start(), None);
        // A mark on the last row moves up as the screen scrolls.
        e.process(b"$ \x1b]133;B\x07");
        assert_eq!(e.input_start(), Some((2, 2)));
        e.process(b"a\r\n");
        assert_eq!(e.input_start(), Some((1, 2)));
        // Scrolled off the screen: gone.
        e.process(b"b\r\nc\r\n");
        assert_eq!(e.input_start(), None);
        // A full history no longer counts what scrolls away.
        let mut small = Emulator::new(2, 20, 1);
        small.process(b"x\r\ny\r\nz\r\n$ \x1b]133;B\x07");
        assert_eq!(small.input_start(), None);
        // Fewer rows take those below the cursor first, the mark's here:
        // it goes with its row, and more rows again do not bring it back.
        let mut e = Emulator::new(5, 20, 10);
        e.process(b"\x1b[5;1H$ \x1b]133;B\x07\x1b[H");
        assert_eq!(e.input_start(), Some((4, 2)));
        e.resize(2, 20);
        assert_eq!(e.input_start(), None);
        e.resize(5, 20);
        assert_eq!(e.input_start(), None);
        // Resized under the alternate screen, the normal screen keeps its
        // size until it shows again, and the mark is kept or dropped then
        // as without the alternate screen.
        for alternate in [false, true] {
            let mut e = Emulator::new(5, 20, 10);
            e.process(b"\x1b[5;1H$ \x1b]133;B\x07");
            if alternate {
                e.process(b"\x1b[?1049h");
            }
            e.resize(3, 20);
            e.process(b"\x1b[?1049l");
            assert_eq!(e.input_start(), Some((2, 2)), "alternate {alternate}");
        }
        let mut e = Emulator::new(5, 20, 10);
        e.process(b"\x1b[5;1H$ \x1b]133;B\x07\x1b[H\x1b[?1049h");
        e.resize(2, 20);
        e.resize(5, 20);
        e.process(b"\x1b[?1049l");
        assert_eq!(e.input_start(), Some((4, 2)), "its row kept");
        e.process(b"\x1b[?1049h");
        e.resize(2, 20);
        e.process(b"\x1b[?1049l");
        assert_eq!(e.input_start(), None, "its row taken on leaving");
    }

    #[test]
    fn osc7_sets_the_working_directory() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b]7;file://host/home/u/my%20dir\x07");
        assert_eq!(e.cwd(), Some(std::path::Path::new("/home/u/my dir")));
        e.process(b"\x1b]7;file://host/C:/Users/u\x07");
        let want = if cfg!(windows) {
            "C:/Users/u"
        } else {
            "/C:/Users/u"
        };
        assert_eq!(e.cwd(), Some(std::path::Path::new(want)));
    }

    #[test]
    fn title_bell_and_clipboard_are_captured() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b]2;my title\x07\x07\x1b]52;c;aGk=\x07");
        assert_eq!(e.title(), Some("my title"));
        e.process(b"\x1b]0;vim; a.rs;\x07");
        assert_eq!(e.title(), Some("vim; a.rs;"), "a title with semicolons");
        assert!(e.take_bell());
        assert!(!e.take_bell());
        assert_eq!(e.take_clipboard(), vec![("c".into(), "aGk=".into())]);
    }

    /// vt1k's parser keeps only so much of an OSC, which cut a long copy's
    /// data short.
    #[test]
    fn a_long_clipboard_copy_is_kept_whole() {
        let data = "QUJD".repeat(1000);
        for selection in ["c", "", "pc"] {
            let mut e = Emulator::new(24, 80, 0);
            let output = format!("\x1b]52;{selection};{data}\x07");
            let (first, rest) = output.as_bytes().split_at(1500);
            e.process(first);
            assert!(!e.is_idle());
            e.process(rest);
            assert_eq!(e.take_clipboard(), vec![(selection.into(), data.clone())]);
            assert!(e.screen().contents().trim().is_empty());
        }
    }

    /// The ESC of an OSC split out of the output still ends the title cut off
    /// before it.
    #[test]
    fn an_osc_split_out_ends_the_sequence_before_it() {
        for osc in ["52;c;aGk=", "11;?", "4;1;red"] {
            let mut e = Emulator::new(24, 80, 0);
            e.process(format!("\x1b]0;tit\x1b]{osc}\x07text").as_bytes());
            assert_eq!(e.title(), Some("tit"), "{osc}");
            assert_eq!(e.screen().contents().trim(), "text", "{osc}");
        }
    }

    #[test]
    fn extended_key_modes_are_tracked() {
        let mut e = Emulator::new(24, 80, 0);
        assert_eq!(e.input_modes().modify_other_keys, 0);
        e.process(b"\x1b[>4;2m");
        assert_eq!(e.input_modes().modify_other_keys, 2);
        // Under `extended-keys off` a request is ignored as it arrives, and
        // a reset under `always` starts at level 1, as tmux's.
        e.set_extended_keys(ExtendedKeys::Off);
        e.process(b"\x1b[>4;1m");
        assert_eq!(e.input_modes().modify_other_keys, 2);
        e.reset_keys();
        assert_eq!(e.input_modes().modify_other_keys, 0);
        e.set_extended_keys(ExtendedKeys::Always);
        e.reset_keys();
        assert_eq!(e.input_modes().modify_other_keys, 1);
        // A level past 2 is none, and `CSI > 4 n` turns keys back off: to
        // level 1 under `always`.
        e.process(b"\x1b[>4;3m");
        assert_eq!(e.input_modes().modify_other_keys, 1);
        e.process(b"\x1b[>4;2m");
        assert_eq!(e.input_modes().asked_keys, 2);
        e.process(b"\x1b[>4n");
        assert_eq!(e.input_modes().modify_other_keys, 1);
        // What the program asked for is kept apart from what `always`
        // gives, for a ConPTY pane.
        assert_eq!(e.input_modes().asked_keys, 0);
        e.process(b"\x1b[>4;1m");
        assert_eq!(e.input_modes().asked_keys, 1);
        e.reset_keys();
        assert_eq!(e.input_modes().asked_keys, 0);
        e.set_extended_keys(ExtendedKeys::On);
        e.process(b"\x1b[>4;3m");
        assert_eq!(e.input_modes().modify_other_keys, 0);
        e.process(b"\x1b[>4;2m\x1b[>4n");
        assert_eq!(e.input_modes().modify_other_keys, 0);
        e.process(b"\x1b[>4;2m");
        e.process(b"\x1b[>1u");
        assert_eq!(e.input_modes().kitty_flags, 1);
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?1u");
        e.process(b"\x1b[<u");
        assert_eq!(e.input_modes().kitty_flags, 0);
        // The query answers the flags tmxr encodes, every one; the stack
        // keeps what was pushed.
        e.process(b"\x1b[>31u");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?31u");
        assert_eq!(e.input_modes().kitty_flags, 31);
        e.process(b"\x1b[=8u");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?8u");
        e.process(b"\x1b[=1;2u");
        assert_eq!(e.input_modes().kitty_flags, 9);
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?9u");
        e.process(b"\x1b[<u");
        assert_eq!(e.input_modes().kitty_flags, 0);
        // A full stack drops its oldest entry: after 20 pushes, popping the
        // limit's worth empties it.
        for flags in 1..=20 {
            e.process(format!("\x1b[>{flags}u").as_bytes());
        }
        e.process(format!("\x1b[<{}u", KITTY_STACK_LIMIT - 1).as_bytes());
        assert_eq!(
            usize::from(e.input_modes().kitty_flags),
            20 - (KITTY_STACK_LIMIT - 1)
        );
        e.process(b"\x1b[<u");
        assert_eq!(e.input_modes().kitty_flags, 0, "the stack holds the limit");
        // A full reset turns both kinds of extended keys off.
        e.process(b"\x1b[>1u\x1b[>4;2m\x1bc");
        assert_eq!(e.input_modes().kitty_flags, 0, "ESC c");
        assert_eq!(e.input_modes().modify_other_keys, 0, "ESC c");
        e.process(b"\x1b[?1h");
        assert!(e.input_modes().app_cursor);
        // Focus reports, in a sequence with a mode vt1k keeps.
        assert!(!e.focus_reports());
        e.process(b"\x1b[?25;1004h");
        assert!(e.focus_reports());
        e.process(b"\x1b[?1004l");
        assert!(!e.focus_reports());
    }

    /// The main and alternate screens keep a kitty flags stack each, as the
    /// protocol has them: a program that leaves the alternate screen
    /// without popping its flags leaves the shell's keys plain.
    #[test]
    fn a_kitty_push_on_the_alternate_screen_stays_there() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b[?1049h\x1b[>1u");
        assert_eq!(e.input_modes().kitty_flags, 1);
        e.process(b"\x1b[?1049l");
        assert_eq!(e.input_modes().kitty_flags, 0);
    }

    /// Push, pop and set act on the screen showing, and each screen's
    /// flags come back with it.
    #[test]
    fn each_screen_keeps_its_kitty_flags_across_a_switch() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b[>8u\x1b[?1049h\x1b[>1u\x1b[?1049l");
        assert_eq!(e.input_modes().kitty_flags, 8, "kept on the main");
        e.process(b"\x1b[?1049h");
        assert_eq!(e.input_modes().kitty_flags, 1, "kept on the alternate");
        e.process(b"\x1b[=0u\x1b[?1049l\x1b[=1;2u\x1b[?1049h");
        assert_eq!(e.input_modes().kitty_flags, 0, "set on the alternate");
        // 47 and 1047 switch screens as 1049 does.
        e.process(b"\x1b[?1049l\x1b[?47h\x1b[<u\x1b[?47l");
        assert_eq!(e.input_modes().kitty_flags, 9, "a pop leaves the other");
        e.process(b"\x1b[?1047h\x1b[>2u\x1b[?1047l");
        assert_eq!(e.input_modes().kitty_flags, 9);
    }

    /// `CSI ? u` answers the flags of the screen showing.
    #[test]
    fn the_kitty_query_answers_the_screens_flags() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b[>1u\x1b[?1049h");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?0u");
        e.process(b"\x1b[>1u\x1b[?1049l\x1b[<u");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?0u");
        e.process(b"\x1b[?1049h");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?1u");
    }

    /// `CSI ? u` answers every flag the program pushed, as the encoder acts
    /// on them all.
    #[test]
    fn the_kitty_query_answers_every_flag() {
        let mut e = Emulator::new(24, 80, 0);
        for flags in [2, 4, 8, 16, 11, 31] {
            e.process(format!("\x1b[={flags}u").as_bytes());
            let want = format!("\x1b[?{flags}u");
            assert_eq!(e.process(b"\x1b[?u"), want.as_bytes());
        }
    }

    /// Each screen's stack holds the limit on its own: filling one drops
    /// nothing from the other.
    #[test]
    fn each_kitty_stack_has_its_own_limit() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b[>9u\x1b[?1049h");
        for flags in 1..=20 {
            e.process(format!("\x1b[>{flags}u").as_bytes());
        }
        e.process(format!("\x1b[<{KITTY_STACK_LIMIT}u").as_bytes());
        assert_eq!(e.input_modes().kitty_flags, 0, "the stack holds the limit");
        e.process(b"\x1b[?1049l");
        assert_eq!(e.input_modes().kitty_flags, 9);
    }

    /// A full reset (`ESC c`) and tmxr's own reset empty both stacks, the
    /// one not showing as well.
    #[test]
    fn resets_empty_both_kitty_stacks() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b[>1u\x1b[?1049h\x1b[>8u\x1b[?1049l\x1bc\x1b[?1049h");
        assert_eq!(e.input_modes().kitty_flags, 0, "ESC c, alternate");
        e.process(b"\x1b[>1u\x1b[?1049l\x1b[>8u\x1b[?1049h\x1bc");
        assert_eq!(e.input_modes().kitty_flags, 0, "ESC c, main");
        e.process(b"\x1b[>8u\x1b[?1049h\x1b[>1u\x1b[?1049l");
        e.reset();
        e.process(b"\x1b[?1049h");
        assert_eq!(e.input_modes().kitty_flags, 0, "reset, alternate");
        e.process(b"\x1b[>1u\x1b[?1049l\x1b[>8u\x1b[?1049h");
        e.reset();
        assert!(e.screen().alternate_screen(), "the reset keeps the screen");
        e.process(b"\x1b[?1049l");
        assert_eq!(e.input_modes().kitty_flags, 0, "reset, main");
    }

    /// `kitty-keys off` drops what both screens pushed and ignores every
    /// push, set and query after it (`CSI ? u` + DA1 answers only DA1, as
    /// a terminal without the protocol); `on` again takes them and answers
    /// queries from then on, with nothing of before brought back.
    #[test]
    fn kitty_keys_off_drops_and_ignores_the_flags() {
        let mut e = Emulator::new(24, 80, 0);
        e.process(b"\x1b[>1u\x1b[?1049h\x1b[>1u");
        e.set_kitty_keys(false);
        assert_eq!(e.input_modes().kitty_flags, 0, "dropped, alternate");
        assert_eq!(e.process(b"\x1b[?u"), b"");
        assert_eq!(e.process(b"\x1b[?u\x1b[c"), b"\x1b[?1;2c");
        for seq in [&b"\x1b[>1u"[..], b"\x1b[=1u", b"\x1b[=1;2u"] {
            e.process(seq);
            assert_eq!(e.input_modes().kitty_flags, 0, "{}", seq.escape_ascii());
            assert_eq!(e.process(b"\x1b[?u"), b"");
        }
        e.process(b"\x1b[?1049l");
        assert_eq!(e.input_modes().kitty_flags, 0, "dropped, main");
        assert_eq!(e.process(b"\x1b[?u\x1b[c"), b"\x1b[?1;2c");
        e.set_kitty_keys(true);
        assert_eq!(e.input_modes().kitty_flags, 0, "not brought back");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?0u");
        assert_eq!(e.process(b"\x1b[?u\x1b[c"), b"\x1b[?0u\x1b[?1;2c");
        e.process(b"\x1b[>1u");
        assert_eq!(e.process(b"\x1b[?u"), b"\x1b[?1u");
    }

    /// The queries the server answers are named in order, each with where
    /// its answer falls among the replies the emulator gives itself.
    #[test]
    fn queries_for_the_server_keep_their_place_among_the_replies() {
        let mut e = Emulator::new(4, 20, 0);
        let replies = e.process(b"\x1b]11;?\x07\x1b[c\x1b[?996n\x1b]12;?\x1b\\");
        let da1 = b"\x1b[?1;2c".len();
        assert_eq!(replies.len(), da1);
        assert_eq!(
            e.take_queries(),
            [
                (
                    0,
                    Query::Colour {
                        which: 11,
                        bel: true
                    }
                ),
                (da1, Query::Theme),
                (
                    da1,
                    Query::Colour {
                        which: 12,
                        bel: false
                    }
                ),
            ]
        );
        assert_eq!(e.take_queries(), []);
    }

    /// A palette entry asked for and not set is named with where its
    /// answer falls among the other replies, for the outer terminal.
    #[test]
    fn an_unset_palette_entry_asked_for_is_named_in_place() {
        let mut e = Emulator::new(4, 20, 0);
        let replies = e.process(b"\x1b]4;1;#102030\x07\x1b[5n\x1b]4;1;?;3;?\x07\x1b[c");
        let status = b"\x1b[0n".len();
        let answer = b"\x1b]4;1;rgb:1010/2020/3030\x07".len();
        assert_eq!(&replies[status + answer..], b"\x1b[?1;2c");
        assert_eq!(
            e.take_queries(),
            [(
                status + answer,
                Query::Palette {
                    index: 3,
                    bel: true
                }
            )]
        );
        // The next output's places are in its own replies.
        e.process(b"\x1b[c\x1b]4;3;?\x1b\\");
        assert_eq!(
            e.take_queries(),
            [(
                b"\x1b[?1;2c".len(),
                Query::Palette {
                    index: 3,
                    bel: false
                }
            )]
        );
    }

    /// The text a pane shows on its first row.
    fn shown_row(e: &Emulator) -> String {
        let shown = e.shown();
        (0..screen_size(e.screen()).1)
            .filter_map(|col| shown.cell(0, col))
            .map(vt1k::Cell::contents)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    /// What `CSI ? 2026 h` shows until `CSI ? 2026 l`: the screen as it
    /// was, its cursor and links with it, whatever the program writes.
    #[test]
    fn synchronized_output_holds_what_the_pane_shows() {
        let mut e = Emulator::new(3, 20, 0);
        e.process(b"\x1b]8;;https://a.example\x1b\\old\x1b]8;;\x1b\\");
        assert!(e.sync_until().is_none());
        let before = std::time::Instant::now();
        e.process(b"\x1b[?2026h\x1b[H\x1b[2Jnew\x1b[2;5H");
        assert!(e.sync_until().is_some_and(|t| t >= before + SYNC_TIMEOUT));
        assert_eq!(shown_row(&e), "old");
        assert_eq!(e.shown().cursor_position(), (0, 3));
        let id = e.shown().cell(0, 0).and_then(vt1k::Cell::hyperlink_id);
        assert_eq!(
            id.and_then(|id| e.shown().hyperlink(id))
                .map(|l| l.uri.as_str()),
            Some("https://a.example")
        );
        // The screen itself has the new text.
        assert_eq!(e.screen().cell(0, 0).map(vt1k::Cell::contents), Some("n"));
        // Another `h` keeps the frame, and puts the end off.
        let first = e.sync_until();
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.process(b"\x1b[?2026h more");
        assert_eq!(shown_row(&e), "old");
        assert!(e.sync_until() > first);
        e.process(b"\x1b[?2026l");
        assert!(e.sync_until().is_none());
        assert_eq!(shown_row(&e), "new");
        assert_eq!(e.shown().cursor_position(), (1, 9));
    }

    /// Each end of a hold tmux 3.8 has: `CSI ? 2026 l` among other modes,
    /// a full reset, `send-keys -R`, a resize, switching screens and the
    /// time running out; and a popup's program holds nothing.
    #[test]
    fn a_hold_ends_as_tmuxs_does() {
        let held = |setup: &dyn Fn(&mut Emulator)| {
            let mut e = Emulator::new(3, 20, 0);
            e.process(b"\x1b[?2026h");
            setup(&mut e);
            e.sync_until().is_some()
        };
        assert!(held(&|_| {}));
        assert!(held(&|e| {
            e.process(b"\x1b[?2004;2026;9999h");
        }));
        assert!(!held(&|e| {
            e.process(b"\x1b[?25;2026l");
        }));
        assert!(!held(&|e| {
            e.process(b"\x1bc");
        }));
        assert!(!held(&|e| e.reset()));
        assert!(!held(&|e| e.resize(4, 20)));
        // The same size is no resize.
        assert!(held(&|e| e.resize(3, 20)));
        assert!(!held(&|e| {
            e.process(b"\x1b[?1049h");
        }));
        assert!(!held(&|e| {
            e.end_sync();
        }));
        let mut popup = Emulator::new(3, 20, 0);
        popup.set_holds_sync(false);
        assert_eq!(popup.process(b"\x1b[?2026h\x1b[?2026$p"), b"\x1b[?2026;2$y");
        assert!(popup.sync_until().is_none());
    }

    /// `CSI 14 t`, `16 t`, and `18 t` report pane pixel size, cell pixel size,
    /// and pane cell size, matching tmux's `input_csi_dispatch_winops`.
    #[test]
    fn winops_queries_report_pixel_and_cell_sizes() {
        let mut e = Emulator::new(24, 80, 0);
        assert_eq!(
            e.process(b"\x1b[14t\x1b[16t\x1b[18t"),
            b"\x1b[4;0;0t\x1b[6;0;0t\x1b[8;24;80t"
        );
        e.set_cell_pixel_size(10, 20);
        assert_eq!(e.cell_pixel_size(), (10, 20));
        assert_eq!(
            e.process(b"\x1b[14t\x1b[16t\x1b[18t"),
            b"\x1b[4;480;800t\x1b[6;20;10t\x1b[8;24;80t"
        );
        e.resize(12, 40);
        assert_eq!(
            e.process(b"\x1b[14t\x1b[16t\x1b[18t"),
            b"\x1b[4;240;400t\x1b[6;20;10t\x1b[8;12;40t"
        );
        // Unrecognised or multi-parameter winops produce no reply.
        assert!(e.process(b"\x1b[19t").is_empty());
        assert!(e.process(b"\x1b[14;2t").is_empty());
    }

    #[test]
    fn osc_133_shell_marks_record_a_c_d_in_order() {
        let mut e = Emulator::new(10, 40, 0);
        assert!(e.take_shell_marks().is_empty());
        e.process(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
        assert_eq!(
            e.take_shell_marks(),
            [
                ShellMark::Prompt,
                ShellMark::CommandStarted,
                ShellMark::CommandFinished,
            ]
        );
        // Taking clears the queue.
        assert!(e.take_shell_marks().is_empty());
    }
}
