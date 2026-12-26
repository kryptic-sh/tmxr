//! The pane snapshot's targets (docs/pane-holders.md): `Emulator::from_snapshot` over
//! any bytes, and a snapshot taken at every idle point against the same
//! output fed straight through.

use std::sync::atomic::{
    AtomicUsize,
    Ordering,
};

use tmxr_term::palette::Palette;
use tmxr_term::{
    Emulator,
    ExtendedKeys,
    InputModes,
    Query,
    ShellMark,
};

/// snapshot_load inputs that loaded, and snapshot_roundtrip's resumes
/// from a snapshot: the replay test checks the seeds reach both.
pub static LOAD_LOADED: AtomicUsize = AtomicUsize::new(0);
pub static ROUNDTRIP_RESUMED: AtomicUsize = AtomicUsize::new(0);

/// snapshot_roundtrip's largest screen, small so each byte's snapshot is
/// cheap.
const ROUNDTRIP_ROWS: u8 = 8;
const ROUNDTRIP_COLS: u8 = 16;
/// Its history limit, where an input asks for one.
const ROUNDTRIP_HISTORY: usize = 8;
/// snapshot_roundtrip saves at every idle point but those after a
/// printable character that followed one, where the idle rule has nothing
/// to get wrong; along a run of those (text) only at one in this many, as
/// each snapshot is a whole screen's. An ESC, a control or a byte of UTF-8
/// is always followed by one: a splitter can hold any of them.
const PLAIN_EVERY: usize = 16;

/// The largest screen snapshot_load resizes a loaded one to.
const LOAD_MAX_SIZE: u16 = 150;

/// What a call's output asked for, taken as the server takes it.
#[derive(Debug, PartialEq)]
struct Effects {
    replies: Vec<u8>,
    queries: Vec<(usize, Query)>,
    bell: bool,
    clipboard: Vec<(String, String)>,
    passthrough: Vec<(Vec<u8>, (u16, u16))>,
    rename: Option<Vec<u8>>,
    shell_marks: Vec<ShellMark>,
}

fn feed(e: &mut Emulator, output: &[u8]) -> Effects {
    let replies = e.process(output);
    Effects {
        replies,
        queries: e.take_queries(),
        bell: e.take_bell(),
        clipboard: e.take_clipboard(),
        passthrough: e.take_passthrough(),
        rename: e.take_rename(),
        shell_marks: e.take_shell_marks(),
    }
}

/// What the server reads of a pane's emulator, its history times exactly
/// or (with `exact` false) only which lines have one: two emulators fed
/// the same output stamp their lines at different moments.
#[derive(Debug, PartialEq)]
struct Read {
    screen: vt1k::Screen,
    idle: bool,
    title: Option<String>,
    cwd: Option<std::path::PathBuf>,
    palette: Palette,
    colours: (Option<u32>, Option<u32>, Option<u32>),
    modes: InputModes,
    marks: (Vec<usize>, Vec<usize>),
    input_start: Option<(u16, u16)>,
    history: (usize, usize),
    times: Vec<u64>,
    held: bool,
    shown: Shown,
}

/// What the pane shows, the screen or the frame a hold keeps.
#[derive(Debug, PartialEq)]
struct Shown {
    cells: Vec<Option<vt1k::Cell>>,
    cursor: (u16, u16),
    hidden: bool,
    style: u8,
    colour: Option<u32>,
}

fn read(e: &mut Emulator, exact: bool) -> Read {
    let (rows, cols) = tmxr_term::screen_size(e.screen());
    let lines = e.history_size() + usize::from(rows);
    let shown = e.shown();
    let cells = (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .map(|(r, c)| shown.cell(r, c).cloned())
        .collect();
    let shown = Shown {
        cells,
        cursor: shown.cursor_position(),
        hidden: shown.hide_cursor(),
        style: shown.cursor_style(),
        colour: shown.cursor_colour(),
    };
    let (fg, bg) = e.palette_colours();
    Read {
        screen: e.screen().clone(),
        idle: e.is_idle(),
        title: e.title().map(str::to_owned),
        cwd: e.cwd().map(std::path::Path::to_path_buf),
        palette: e.palette().clone(),
        colours: (e.cursor_colour(), fg, bg),
        modes: e.input_modes(),
        marks: (e.prompt_lines(false), e.prompt_lines(true)),
        input_start: e.input_start(),
        history: (e.history_size(), e.history_limit()),
        times: (0..lines)
            .map(|l| e.line_time(l))
            .map(|t| if exact { t } else { u64::from(t != 0) })
            .collect(),
        held: e.sync_until().is_some(),
        shown,
    }
}

/// The emulator stays within the size it says it is: the cursor on the
/// screen, a cell at every place of it and of what it shows, the history
/// within its limit, and the marks on its lines.
fn check_bounds(e: &mut Emulator) {
    let (rows, cols) = tmxr_term::screen_size(e.screen());
    let (r, c) = e.screen().cursor_position();
    assert!(
        r < rows && c <= cols,
        "cursor {r},{c} outside {rows}x{cols}"
    );
    let shown = e.shown();
    let (r, c) = shown.cursor_position();
    assert!(r < rows && c <= cols, "shown cursor {r},{c} outside");
    for row in 0..rows {
        for col in 0..cols {
            assert!(e.screen().cell(row, col).is_some(), "no cell {row},{col}");
            assert!(shown.cell(row, col).is_some(), "no shown cell {row},{col}");
        }
    }
    if !e.screen().alternate_screen() {
        assert!(
            e.history_size() <= e.history_limit(),
            "history over its limit"
        );
    }
    let lines = e.history_size() + usize::from(rows);
    for output in [false, true] {
        let marks = e.prompt_lines(output);
        assert!(marks.iter().all(|&l| l < lines), "a mark past the lines");
    }
    if let Some((r, c)) = e.input_start() {
        assert!(r < rows && c <= cols, "input start {r},{c} outside");
    }
    for line in 0..lines {
        e.line_time(line);
    }
}

/// After a step of snapshot_load: the emulator is within its size, and
/// where its output left it idle its own snapshot loads, reading as it
/// does. A loaded state that later steps lead out of what a load accepts
/// shows at the step that did it, not only if the end is still there.
fn step(e: &mut Emulator, what: &str) {
    check_bounds(e);
    if !e.is_idle() {
        return;
    }
    let bytes = e
        .snapshot()
        .expect("an idle emulator with its effects taken snapshots");
    let mut again = Emulator::from_snapshot(&bytes)
        .unwrap_or_else(|err| panic!("{what}: its own snapshot refused: {err}"));
    assert_eq!(
        read(&mut again, true),
        read(e, true),
        "{what}: changed by a snapshot"
    );
}

/// A snapshot file: any bytes are loaded or refused, never a panic. One
/// that loads stays within its size through more output, resizes and the
/// alternate screen, and after each of them its own snapshot loads again
/// ([`step`]).
///
/// The first two bytes (little-endian) say how many of the rest are the
/// snapshot; what follows it is output to go on with.
pub fn snapshot_load(data: &[u8]) {
    let [lo, hi, rest @ ..] = data else {
        return;
    };
    let at = usize::from(u16::from_le_bytes([*lo, *hi])).min(rest.len());
    let (snapshot, output) = rest.split_at(at);
    let Ok(mut e) = Emulator::from_snapshot(snapshot) else {
        return;
    };
    LOAD_LOADED.fetch_add(1, Ordering::Relaxed);
    step(&mut e, "loaded");
    feed(&mut e, output);
    step(&mut e, "its output");
    let (rows, cols) = tmxr_term::screen_size(e.screen());
    for (rows, cols) in [
        (rows.saturating_add(3), cols / 2),
        (rows / 2, cols.saturating_add(5)),
    ] {
        e.resize(rows.min(LOAD_MAX_SIZE), cols.min(LOAD_MAX_SIZE));
        step(&mut e, "a resize");
        feed(&mut e, b"\x1b[?1049h\x1b[999Btext\r\n");
        step(&mut e, "the alternate screen");
        feed(&mut e, b"\x1b[?1049l\x1b[999Smore\r\n");
        step(&mut e, "the normal screen again");
        feed(
            &mut e,
            b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b[?2026h\x1b[?2026l",
        );
        step(&mut e, "a prompt");
    }
    feed(&mut e, b"\x18\x1b\\\x07");
    step(&mut e, "the end");
}

/// Output fed to two emulators a byte at a time, one of them saved and
/// loaded at the points it is idle (all but some in runs of text,
/// [`PLAIN_EVERY`]): at the end the two read the same, and
/// every byte's effects were the same. A snapshot taken where the idle rule
/// is wrong resumes reading the output another way, and shows here.
///
/// Header bytes: rows, columns, options (history, kitty-keys off,
/// extended-keys, no synchronized output, no alternate screen, the
/// cursor-style option), how much goes in the first call, after which
/// byte of the rest both are resized, and to what size; then the output.
pub fn snapshot_roundtrip(data: &[u8]) {
    let &[rows, cols, options, first, at, resize, ref rest @ ..] = data else {
        return;
    };
    let n = |v: u8, max: u8| u16::from(v % max) + 1;
    let (rows, cols) = (n(rows, ROUNDTRIP_ROWS), n(cols, ROUNDTRIP_COLS));
    let resize = (
        n(resize >> 4, ROUNDTRIP_ROWS),
        n(resize & 0xf, ROUNDTRIP_COLS),
    );
    let history = if options & 1 != 0 {
        ROUNDTRIP_HISTORY
    } else {
        0
    };
    let extended = match (options >> 2) & 3 {
        0 => ExtendedKeys::On,
        1 => ExtendedKeys::Off,
        _ => ExtendedKeys::Always,
    };
    let new = || {
        let mut e = Emulator::new(rows, cols, history);
        e.set_extended_keys(extended);
        e.reset_keys();
        e.set_kitty_keys(options & 2 == 0);
        e.set_holds_sync(options & 16 == 0);
        e.set_alternate_screen(options & 32 == 0);
        e.set_cursor_style_option((options >> 6) * 2);
        e
    };

    let (head, tail) = rest.split_at(usize::from(first).min(rest.len()));
    let at = usize::from(at) % (tail.len() + 1);
    let mut whole = new();
    let mut p = new();
    assert_eq!(feed(&mut p, head), feed(&mut whole, head), "the first call");
    // Idle points the last snapshot was taken this many before.
    let mut since = PLAIN_EVERY;
    for i in 0..=tail.len() {
        let was_idle = p.is_idle();
        let text = i > 0 && (0x20..0x7f).contains(&tail[i - 1]);
        if i > 0 {
            let byte = &tail[i - 1..i];
            assert_eq!(feed(&mut p, byte), feed(&mut whole, byte), "byte {i}");
        }
        if i == at {
            p.resize(resize.0, resize.1);
            whole.resize(resize.0, resize.1);
        }
        if !p.is_idle() {
            continue;
        }
        since += 1;
        if was_idle && text && i != at && since < PLAIN_EVERY {
            continue;
        }
        since = 0;
        // A hold's time left goes down between two snapshots, so a held
        // pane is compared by what it reads instead of by its bytes.
        let held = p.sync_until().is_some().then(|| read(&mut p, true));
        let bytes = p
            .snapshot()
            .unwrap_or_else(|err| panic!("byte {i}: idle and taken, refused: {err}"));
        p = Emulator::from_snapshot(&bytes)
            .unwrap_or_else(|err| panic!("byte {i}: its own snapshot refused: {err}"));
        match held {
            Some(before) => assert_eq!(read(&mut p, true), before, "byte {i}: changed"),
            None => assert!(
                p.snapshot().is_ok_and(|again| again == bytes),
                "byte {i}: changed by a snapshot"
            ),
        }
        ROUNDTRIP_RESUMED.fetch_add(1, Ordering::Relaxed);
    }

    for end in [&b""[..], b"\x18x"] {
        assert_eq!(feed(&mut p, end), feed(&mut whole, end), "the end");
        assert_eq!(read(&mut p, false), read(&mut whole, false), "read apart");
    }
}
