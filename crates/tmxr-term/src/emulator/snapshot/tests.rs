//! Snapshots taken, loaded and refused.

use super::*;
use crate::{
    Query,
    ShellMark,
};

/// What a call's output asked for, taken as the server takes it after
/// each read.
#[derive(Debug, Default, PartialEq)]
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

/// `e` through a snapshot.
fn reload(e: &Emulator) -> Emulator {
    let bytes = e
        .snapshot()
        .unwrap_or_else(|err| panic!("snapshot refused: {err}"));
    Emulator::from_snapshot(&bytes).unwrap_or_else(|err| panic!("its own snapshot refused: {err}"))
}

/// Every field of an emulator and its hooks that outlives a call, but
/// when a hold ends (an `Instant`, not comparable across a load); its
/// times exactly, or with `exact` false only which lines have one.
#[derive(Debug, PartialEq)]
struct State {
    screen: vt1k::Screen,
    split: bool,
    idle: bool,
    palette: Palette,
    scrollback: usize,
    history: usize,
    times: Vec<u64>,
    times_from: usize,
    history_end: usize,
    dropped: usize,
    prompts: BTreeSet<usize>,
    outputs: BTreeSet<usize>,
    title: Option<String>,
    cwd: Option<PathBuf>,
    keys: (u8, u8, ExtendedKeys),
    cursor_style_option: u8,
    kitty: ([Vec<u8>; 2], bool),
    colours: [Option<u32>; 3],
    input_mark: Option<(usize, u16, u16)>,
    holds_sync: bool,
    hold: Option<Frame>,
}

fn state(e: &Emulator, exact: bool) -> State {
    let h = e.parser.callbacks();
    State {
        screen: e.parser.screen().clone(),
        split: e.split,
        idle: e.is_idle(),
        palette: e.palette.clone(),
        scrollback: e.scrollback,
        history: e.history,
        times: e
            .times
            .iter()
            .map(|&t| if exact { t } else { u64::from(t != 0) })
            .collect(),
        times_from: e.times_from,
        history_end: e.history_end,
        dropped: h.dropped,
        prompts: h.prompts.clone(),
        outputs: h.outputs.clone(),
        title: h.title.clone(),
        cwd: h.cwd.clone(),
        keys: (h.modify_other_keys, h.asked_keys, h.extended_keys),
        cursor_style_option: h.cursor_style_option,
        kitty: (h.kitty_flags.clone(), h.kitty_off),
        colours: [h.cursor_colour, h.palette_fg, h.palette_bg],
        input_mark: h.input_mark,
        holds_sync: h.holds_sync,
        hold: h.hold.as_ref().map(|hold| hold.frame.clone()),
    }
}

/// A pane as a test leaves it: its size, history limit and what was done
/// to it.
struct Scenario {
    name: &'static str,
    size: (u16, u16, usize),
    steps: fn(&mut Emulator),
}

/// Output from each corner of what the emulator keeps, much of it the
/// emulator's own tests' screens.
const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "colours and attributes",
        size: (4, 30, 10),
        steps: |e| {
            feed(
                e,
                b"\x1b[1;31mred\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[48;5;200mbg\x1b[4:3mcurly\
                  \x1b[58;5;9munder\x1b[m\r\n\x1b[7;3;9mrev\x1b[2;5mdim\x1b[m wide \xe6\x97\xa5\xe6\x9c\xac",
            );
        },
    },
    Scenario {
        name: "the alternate screen showing",
        size: (5, 20, 10),
        steps: |e| {
            feed(e, b"main 1\r\nmain 2\x1b[?1049h\x1b[2;3Halt\x1b[?25l");
        },
    },
    Scenario {
        name: "the alternate screen left after a resize under it",
        size: (5, 20, 10),
        steps: |e| {
            feed(e, b"0123456789abcdef\r\nx\x1b[?1049halt");
            e.resize(4, 8);
            feed(e, b"\x1b[?1049l");
        },
    },
    Scenario {
        name: "scrollback with history times and a rewrap",
        size: (2, 10, 100),
        steps: |e| {
            feed(e, b"0123456789\r\nb\r\nc\r\nd\r\ne");
            e.resize(2, 5);
        },
    },
    Scenario {
        name: "lines the screen took back from the history",
        size: (3, 10, 10),
        steps: |e| {
            feed(e, b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
            e.resize(6, 10);
        },
    },
    Scenario {
        name: "lines taken back from history, then alternate screen",
        size: (2, 10, 10),
        steps: |e| {
            feed(e, b"a\r\nb\r\nc\r\nd");
            e.resize(3, 10);
            feed(e, b"\x1b[?1049hvim");
        },
    },
    Scenario {
        name: "a full history losing lines off its top",
        size: (2, 10, 3),
        steps: |e| {
            for i in 0..10 {
                feed(e, format!("x{i}\r\n").as_bytes());
            }
        },
    },
    Scenario {
        name: "prompt marks as the history drops lines",
        size: (3, 20, 5),
        steps: |e| {
            for i in 0..10 {
                feed(
                    e,
                    format!("\x1b]133;A\x07p{i}\r\n\x1b]133;C\x07o{i}\r\n").as_bytes(),
                );
            }
        },
    },
    Scenario {
        name: "an input mark and a cleared history",
        size: (4, 20, 10),
        steps: |e| {
            feed(
                e,
                b"a\r\nb\r\nc\r\nd\r\ne\r\n\x1b]133;A\x07$ \x1b]133;B\x07",
            );
            e.clear_history();
            feed(e, b"\x1b]133;A\x07$ \x1b]133;B\x07ls");
        },
    },
    Scenario {
        name: "an input mark below a shorter alternate screen",
        size: (5, 20, 10),
        steps: |e| {
            feed(e, b"\x1b[5;1H$ \x1b]133;B\x07\x1b[H\x1b[?1049h");
            e.resize(2, 20);
        },
    },
    Scenario {
        name: "a title, a directory and colours",
        size: (3, 20, 0),
        steps: |e| {
            feed(
                e,
                b"\x1b]0;vim; a.rs;\x07\x1b]7;file://host/tmp/a%20b\x07\
                  \x1b]12;rgb:12/34/56\x07\x1b]10;#102030\x07\x1b]11;rgb:aa/bb/cc\x1b\\",
            );
        },
    },
    Scenario {
        name: "palette entries set and unset",
        size: (3, 20, 0),
        steps: |e| {
            feed(
                e,
                b"\x1b]4;1;red;2;#102030;200;rgb:01/02/03\x07\x1b]104;2\x07",
            );
        },
    },
    Scenario {
        name: "palette entries all unset again",
        size: (3, 20, 0),
        steps: |e| {
            feed(e, b"\x1b]104;5\x07");
        },
    },
    Scenario {
        name: "kitty flags on both screens",
        size: (3, 20, 0),
        steps: |e| {
            feed(
                e,
                b"\x1b[>1u\x1b[>5u\x1b[=3;2u\x1b[?1049h\x1b[>3u\x1b[?1049l",
            );
        },
    },
    Scenario {
        name: "a full kitty stack",
        size: (3, 20, 0),
        steps: |e| {
            for i in 0..2 * KITTY_STACK_LIMIT {
                feed(e, format!("\x1b[>{i}u").as_bytes());
            }
        },
    },
    Scenario {
        name: "modifyOtherKeys under extended-keys always",
        size: (3, 20, 0),
        steps: |e| {
            e.set_extended_keys(ExtendedKeys::Always);
            feed(e, b"\x1b[>4;2m");
            e.set_extended_keys(ExtendedKeys::On);
        },
    },
    Scenario {
        name: "modifyOtherKeys in force but not asked for",
        size: (3, 20, 0),
        steps: |e| {
            e.set_extended_keys(ExtendedKeys::Always);
            feed(e, b"\x1b[>4;2m\x1b[>4n");
        },
    },
    Scenario {
        name: "options: kitty-keys and extended-keys off, a cursor style, no alternate screen",
        size: (3, 20, 0),
        steps: |e| {
            e.set_kitty_keys(false);
            e.set_extended_keys(ExtendedKeys::Off);
            e.set_cursor_style_option(5);
            e.set_alternate_screen(false);
            e.set_holds_sync(false);
            feed(e, b"\x1b[>4;1m\x1b[>1u\x1b[?2026hx");
        },
    },
    Scenario {
        name: "a sync hold over a hyperlink",
        size: (3, 20, 0),
        steps: |e| {
            feed(e, b"\x1b]8;id=1;https://a.example\x1b\\old\x1b]8;;\x1b\\");
            feed(e, b"\x1b[?2026h\x1b[H\x1b[2Jnew\x1b[2;5H\x1b[3 q");
        },
    },
    Scenario {
        name: "modes, a scroll region and tab stops",
        size: (6, 30, 0),
        steps: |e| {
            feed(
                e,
                b"\x1b[?1h\x1b=\x1b[?1002h\x1b[?1006h\x1b[?1005h\x1b[?1004h\x1b[?2004h\
                  \x1b[4h\x1b[?7l\x1b[34l\x1b[5 q\x1b[2;4r\x1b[?6h\x1b[3g\x1b[1;7H\x1bH\x1b[2;3H",
            );
        },
    },
    Scenario {
        name: "a view scrolled back",
        size: (3, 10, 10),
        steps: |e| {
            for i in 0..8 {
                feed(e, format!("line {i}\r\n").as_bytes());
            }
            e.screen_mut().set_scrollback(3);
        },
    },
    Scenario {
        name: "a reset and a full reset",
        size: (3, 20, 10),
        steps: |e| {
            feed(
                e,
                b"a\r\nb\r\nc\r\nd\x1b]4;1;red\x07\x1b[>1u\x1b[?2004h\x1bc",
            );
            feed(e, b"after\x1b[?1h");
            e.reset();
        },
    },
    Scenario {
        name: "a resize with reflow and marks",
        size: (3, 12, 20),
        steps: |e| {
            feed(
                e,
                b"\x1b]133;A\x07$ a long command line\r\n\x1b]133;C\x07out\r\nmore\r\n\x1b]133;A\x07$ ",
            );
            e.resize(5, 6);
            feed(e, b"next");
            e.resize(2, 30);
        },
    },
];

/// What the tail fed after each scenario asks for and changes: modes and
/// state the server reads back as replies, then more of everything.
const TAIL: &[&[u8]] = &[
    b"\x1b[?1$p\x1b[?1000$p\x1b[?1006$p\x1b[?2004$p\x1b[?2026$p\x1b[?12$p\x1b[4$p",
    b"\x1b[6n\x1b[?u\x1bP$q q\x1b\\\x1b]4;1;?\x07\x1b]4;7;?\x1b\\\x1b]10;?\x07\x1b]12;?\x07",
    b"more\r\n\x1b]133;A\x07p\r\n\x1b]133;C\x07o\r\n\x1b]133;B\x07",
    b"\x1b[>4;1m\x1b[>2u\x1b[?u\x1b[?2026l\x1b]2;new\x07\x07\x1b]52;c;aGk=\x07",
    b"\x1bPtmux;\x1b\x1b[1m\x1b\\\x1bkname\x1b\\\x1b[?1049l\x1b[?1049h\x1b[?1049ltail\r\n",
    b"\x1b]4;3;blue\x07\x1b]104\x07\x1b[3;1H\x1b[0c\x1b[>c\x1b[5n\x1b]133;A\x07end",
];

#[test]
fn every_scenario_loads_as_it_was() {
    for s in SCENARIOS {
        let (rows, cols, history) = s.size;
        let mut e = Emulator::new(rows, cols, history);
        (s.steps)(&mut e);
        assert!(e.is_idle(), "{}", s.name);
        assert_eq!(state(&reload(&e), true), state(&e, true), "{}", s.name);
    }
}

/// Fed the same after a load, an emulator goes on as the one never saved:
/// the same replies and effects, and the same state, in what the server
/// reads through the accessors too.
#[test]
fn every_scenario_resumed_goes_on_as_straight_through() {
    for s in SCENARIOS {
        let (rows, cols, history) = s.size;
        let mut straight = Emulator::new(rows, cols, history);
        (s.steps)(&mut straight);
        let mut resumed = reload(&straight);
        for (i, piece) in TAIL.iter().enumerate() {
            assert_eq!(
                feed(&mut resumed, piece),
                feed(&mut straight, piece),
                "{}: tail {i}",
                s.name
            );
            assert_eq!(
                state(&resumed, false),
                state(&straight, false),
                "{}",
                s.name
            );
        }
        resumed.resize(rows + 2, cols.saturating_sub(3).max(1));
        straight.resize(rows + 2, cols.saturating_sub(3).max(1));
        assert_eq!(
            state(&resumed, false),
            state(&straight, false),
            "{}",
            s.name
        );
        let read = |e: &mut Emulator| {
            (
                e.prompt_lines(false),
                e.prompt_lines(true),
                e.input_start(),
                e.input_modes(),
                e.sync_until().is_some(),
                (0..e.history_size() + usize::from(rows) + 2)
                    .map(|l| e.line_time(l) != 0)
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(read(&mut resumed), read(&mut straight), "{}", s.name);
    }
}

/// A snapshot taken where the output stops at a call's end but not at a
/// sequence's: each is refused until the sequence ends. Each case runs with
/// passthrough split and not, whatever this host does
/// ([`passthrough_supported`]): unsplit, vt1k reads `ESC k` as an escape of
/// its own, ended at the `k`, so the name after it is text and nothing is
/// open.
#[test]
fn a_snapshot_waits_for_the_output_to_be_idle() {
    // The output, the rest of its sequence, and whether it leaves the
    // emulator idle with passthrough not split.
    let cases: &[(&[u8], &[u8], bool)] = &[
        (b"\x1b[3", b"1m", false),
        (b"\xe6\x97", b"\xa5", false),
        (b"\x1b", b"[m", false),
        (b"\x1b]0;tit", b"le\x07", false),
        (b"\x1bPtmux;x", b"\x1b\\", false),
        (b"\x1bkna", b"me\x1b\\", true),
        (b"\x1b]4;1;re", b"d\x07", false),
        (b"\x1b]10;", b"#102030\x07", false),
    ];
    for split in [true, false] {
        for &(open, close, idle_unsplit) in cases {
            let mut e = Emulator::new(3, 20, 0);
            e.split = split;
            feed(&mut e, open);
            let idle = !split && idle_unsplit;
            assert_eq!(e.is_idle(), idle, "{open:?} split {split}");
            if !idle {
                assert!(
                    matches!(e.snapshot(), Err(SnapshotError::NotIdle)),
                    "{open:?} split {split}"
                );
            }
            feed(&mut e, close);
            assert!(e.is_idle(), "{open:?} {close:?} split {split}");
            assert!(e.snapshot().is_ok(), "{open:?} {close:?} split {split}");
        }
    }
}

#[test]
fn each_splitter_holding_a_piece_is_not_idle() {
    let mut e = Emulator::new(3, 20, 0);
    e.modes.split(b"\x1b]4;1");
    assert!(e.parser.is_idle() && !e.is_idle(), "the mode splitter");
    let mut e = Emulator::new(3, 20, 0);
    e.dcs.split(b"\x1bPtmux;");
    assert!(e.parser.is_idle() && !e.is_idle(), "the DCS splitter");
}

/// A screen resized behind the emulator's back holds a rewrap a load
/// refuses, so a snapshot is refused too; resized through the emulator, it
/// is taken and the snapshot loads.
#[test]
fn a_rewrap_not_taken_is_not_snapshot() {
    let mut e = busy();
    let (rows, cols) = e.screen().size();
    let narrower = std::num::NonZeroU16::new(cols.get() - 1).unwrap();
    e.screen_mut().set_size(rows, narrower);
    assert!(matches!(
        e.snapshot(),
        Err(SnapshotError::Invalid("a rewrap not taken"))
    ));
    let mut e = busy();
    e.resize(rows.get(), narrower.get());
    reload(&e);
}

/// A snapshot carries no effects: each is refused until it is taken. The
/// passthrough and the rename come from the DCS splitter, so passthrough is
/// split here whatever this host does ([`passthrough_supported`]).
#[test]
fn a_snapshot_waits_for_the_effects_to_be_taken() {
    type Take = fn(&mut Emulator);
    let cases: Vec<(&str, &[u8], Take)> = vec![
        ("bell", b"\x07", |e| {
            e.take_bell();
        }),
        ("clipboard", b"\x1b]52;c;aGk=\x07", |e| {
            e.take_clipboard();
        }),
        ("query", b"\x1b]10;?\x07", |e| {
            e.take_queries();
        }),
        ("passthrough", b"\x1bPtmux;\x1b\x1b[1m\x1b\\", |e| {
            e.take_passthrough();
        }),
        ("rename", b"\x1bkname\x1b\\", |e| {
            e.take_rename();
        }),
        ("shell_marks", b"\x1b]133;A\x07", |e| {
            e.take_shell_marks();
        }),
    ];
    for (name, output, take) in cases {
        let mut e = Emulator::new(3, 20, 0);
        e.split = true;
        e.process(output);
        assert!(e.is_idle(), "{name}");
        assert!(
            matches!(e.snapshot(), Err(SnapshotError::PendingEffects)),
            "{name}"
        );
        take(&mut e);
        assert!(e.snapshot().is_ok(), "{name}");
    }
    // Replies are returned by the call that made them, so only a reply
    // left behind some other way is waiting.
    let mut e = Emulator::new(3, 20, 0);
    e.parser.callbacks_mut().replies.push(b'x');
    assert!(matches!(e.snapshot(), Err(SnapshotError::PendingEffects)));
}

/// A pane with a little of everything, for the refusals to break.
fn busy() -> Emulator {
    let mut e = Emulator::new(4, 20, 10);
    for i in 0..12 {
        let line = format!("\x1b]133;A\x07$ {i}\r\n\x1b]133;C\x07out {i}\r\n");
        feed(&mut e, line.as_bytes());
    }
    feed(
        &mut e,
        b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b]2;title\x07\x1b]4;9;red\x07",
    );
    feed(&mut e, b"\x1b]12;#010203\x07\x1b[>4;2m");
    for i in 0..=KITTY_STACK_LIMIT {
        feed(&mut e, format!("\x1b[>{i}u").as_bytes());
    }
    feed(
        &mut e,
        b"\x1b]8;;https://a.example\x1b\\link\x1b]8;;\x1b\\\x1b[?2026h",
    );
    assert!(e.is_idle());
    e
}

/// `e`'s snapshot with its v2 body changed by `change`.
fn broken_v2(e: &Emulator, change: impl FnOnce(&mut BodyV2<'static>)) -> Vec<u8> {
    let bytes = e.snapshot().unwrap();
    let (version, body) = read_header(&bytes).unwrap();
    assert_eq!(version, SNAPSHOT_VERSION);
    let mut v2: BodyV2<'static> = postcard::from_bytes(body).unwrap();
    change(&mut v2);
    let mut out = header();
    out.extend(postcard::to_stdvec(&v2).unwrap());
    out
}

/// `e`'s snapshot with its body changed by `change`.
fn broken(e: &Emulator, change: impl FnOnce(&mut Body<'static>)) -> Vec<u8> {
    broken_v2(e, |v2| change(&mut v2.body))
}

fn refusal(bytes: &[u8]) -> SnapshotError {
    match Emulator::from_snapshot(bytes) {
        Ok(_) => panic!("loaded"),
        Err(e) => e,
    }
}

/// A hold goes on as long after a load as it had left before it, and one
/// whose time ran out is out after it too.
#[test]
fn a_hold_keeps_the_time_it_had_left() {
    let e = busy();
    let until = e.sync_until().expect("a hold");
    let loaded = reload(&e).sync_until().expect("a hold loaded");
    // Later only by the moment between taking and loading.
    let slack = Duration::from_millis(500);
    assert!(
        until <= loaded && loaded < until + slack,
        "{until:?} {loaded:?}"
    );
    let mut e = busy();
    e.parser.callbacks_mut().hold.as_mut().unwrap().until = Instant::now();
    let loaded = reload(&e).sync_until().expect("a hold loaded");
    assert!(loaded <= Instant::now());
}

/// Rewrapping is on in every emulator, so one loaded has it on whatever
/// the snapshot's screen says.
#[test]
fn a_loaded_screen_rewraps() {
    let e = busy();
    let loaded = Emulator::from_snapshot(&broken(&e, |b| b.screen.to_mut().set_reflow(false)));
    assert_eq!(loaded.unwrap().parser.screen(), e.parser.screen());
}

/// While the alternate screen shows, the history limit is still the normal
/// screen's: vt1k reads the screen in view's as none then.
#[test]
fn the_history_limit_is_checked_on_the_alternate_screen() {
    let mut e = busy();
    feed(&mut e, b"\x1b[?1049hvim");
    assert!(e.screen().alternate_screen() && e.screen().scrollback_capacity() == 0);
    assert_eq!(state(&reload(&e), true), state(&e, true));
    for limit in [0, e.scrollback + 1] {
        match refusal(&broken(&e, |b| b.scrollback = limit)) {
            SnapshotError::Invalid(why) => assert_eq!(why, "the history limit is not the screen's"),
            other => panic!("{limit}: refused as {other}"),
        }
    }
    for bad_end in [
        e.parser.callbacks().dropped - 1,
        e.parser.callbacks().dropped + e.scrollback + 1,
    ] {
        match refusal(&broken_v2(&e, |v2| v2.history_end = bad_end)) {
            SnapshotError::Invalid(why) => assert_eq!(why, "the history end is out of range"),
            other => panic!("{bad_end}: refused as {other}"),
        }
    }
}

/// Growing the screen takes lines back from history while keeping their
/// timestamps past `history_end`; snapshotting on the alternate screen and
/// reloading must preserve both `history_end` and those timestamps.
#[test]
fn alt_screen_snapshot_preserves_lines_taken_back_from_history() {
    let mut e = Emulator::new(2, 10, 100);
    feed(&mut e, b"a\r\nb\r\nc\r\nd");
    assert_eq!(e.history_size(), 2);
    e.times = VecDeque::from([10, 20]);
    // Grow by 1 row: `b` moves back onto the normal screen, keeping its time.
    e.resize(3, 10);
    assert_eq!(e.history_size(), 1);
    assert_eq!(e.times.len(), 2);
    assert_eq!((e.line_time(0), e.line_time(1)), (10, 20));

    // Enter alternate screen, snapshot, and reload.
    feed(&mut e, b"\x1b[?1049hvim");
    assert!(e.screen().alternate_screen());
    let mut reloaded = reload(&e);
    assert_eq!(state(&reloaded, true), state(&e, true));

    // Leave alternate screen: both history line `a` and taken-back screen line
    // `b` keep their original timestamps without truncation.
    feed(&mut e, b"\x1b[?1049l");
    feed(&mut reloaded, b"\x1b[?1049l");
    assert_eq!(state(&reloaded, true), state(&e, true));
    assert_eq!((reloaded.line_time(0), reloaded.line_time(1)), (10, 20));
    assert_eq!(reloaded.line_time(2), 0);
}

/// A v1 snapshot (v0.19.0, without `history_end`) still loads cleanly.
#[test]
fn v1_snapshot_still_loads() {
    let e = golden_pane();
    let v2_bytes = e.snapshot().unwrap();
    let (_, v2_body) = read_header(&v2_bytes).unwrap();
    let v2: BodyV2<'static> = postcard::from_bytes(v2_body).unwrap();
    let mut v1_bytes = MAGIC.to_vec();
    v1_bytes.extend(SNAPSHOT_VERSION_V1.to_le_bytes());
    v1_bytes.push(VT1K_VERSION_LEN);
    v1_bytes.extend(vt1k::VERSION.as_bytes());
    v1_bytes.extend(postcard::to_stdvec(&v2.body).unwrap());
    let loaded = Emulator::from_snapshot(&v1_bytes).unwrap();
    assert_eq!(state(&loaded, true), state(&e, true));
}

/// A pane with most of what a snapshot keeps set, but no hold (its time
/// left differs from one snapshot to the next) and its history times
/// fixed, for [`GOLDEN`].
fn golden_pane() -> Emulator {
    let mut e = Emulator::new(4, 12, 6);
    feed(
        &mut e,
        b"\x1b[1;31mred\x1b[m \xe6\x97\xa5\r\n\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07a\r\nb\r\nc\r\n\
          \x1b]133;A\x07$ \x1b]133;B\x07\x1b]2;title\x07\x1b]7;file://h/tmp\x07\x1b]4;9;red\x07\
          \x1b]12;#010203\x07\x1b]10;#040506\x07\x1b]11;#070809\x07\x1b[>4;2m\x1b[>5u\x1b[?1h",
    );
    e.set_cursor_style_option(3);
    for time in &mut e.times {
        *time = 1_700_000_000;
    }
    e
}

/// [`golden_pane`]'s snapshot, as this format wrote it.
const GOLDEN: &[u8] = include_bytes!("golden.snapshot");

/// Where [`GOLDEN`] is, to write it again.
const GOLDEN_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/emulator/snapshot/golden.snapshot"
);

/// The format is still the one written at this [`SNAPSHOT_VERSION`]: a
/// change to it fails here until the version moves on, so a server never
/// misreads a snapshot an older one wrote. `TMXR_WRITE_GOLDEN_SNAPSHOT=1`
/// writes the file again.
#[test]
fn the_format_is_the_one_its_version_names() {
    let bytes = golden_pane().snapshot().unwrap();
    if std::env::var_os("TMXR_WRITE_GOLDEN_SNAPSHOT").is_some() {
        std::fs::write(GOLDEN_PATH, &bytes).unwrap();
    }
    assert!(
        bytes == GOLDEN,
        "the snapshot format changed: move SNAPSHOT_VERSION on (unless only \
         vt1k's version did, which the header refuses by itself), then write \
         {GOLDEN_PATH} again with TMXR_WRITE_GOLDEN_SNAPSHOT=1"
    );
    let loaded = Emulator::from_snapshot(GOLDEN).unwrap();
    assert_eq!(state(&loaded, true), state(&golden_pane(), true));
}

#[test]
fn a_busy_pane_holds_what_the_refusals_break() {
    let e = busy();
    let h = e.parser.callbacks();
    assert!(e.parser.screen().scrollback_len() > 0);
    assert!(!h.prompts.is_empty() && !h.outputs.is_empty());
    assert!(h.input_mark.is_some() && h.hold.is_some());
    assert!(e.palette.entries().is_some() && !e.times.is_empty());
    assert!(h.kitty_flags[0].len() == KITTY_STACK_LIMIT);
    // Changed by nothing, it loads.
    assert!(Emulator::from_snapshot(&broken(&e, |_| {})).is_ok());
}

/// Each state no emulator holds, refused for its reason.
#[test]
fn state_no_emulator_holds_is_refused() {
    type Break = (fn(&mut Body<'static>), &'static str);
    let breaks: &[Break] = &[
        (
            |b| b.scrollback += 1,
            "the history limit is not the screen's",
        ),
        (
            |b| b.dropped = MAX_LINE + 1,
            "the lines the history lost are too many",
        ),
        (
            |b| {
                let lines = b.screen.scrollback_len() + usize::from(u16::MAX) + 1;
                b.times.to_mut().resize(lines, 0);
            },
            "more history times than lines",
        ),
        (
            |b| {
                let past = b.dropped + b.scrollback + usize::from(u16::MAX);
                b.prompts.to_mut().insert(past);
            },
            "a prompt mark past every line there could be",
        ),
        (
            |b| {
                let past = b.dropped + b.scrollback + usize::from(u16::MAX);
                b.outputs.to_mut().insert(past);
            },
            "a prompt mark past every line there could be",
        ),
        (
            |b| b.input_mark = Some((b.scrollback + 1, 0, 0)),
            "the input mark is off the history or the screen",
        ),
        (
            |b| {
                let cols = crate::screen_size(&b.screen).1;
                b.input_mark = Some((0, 0, cols + 1));
            },
            "the input mark is off the history or the screen",
        ),
        (
            |b| {
                let (history, rows) = (b.screen.scrollback_len(), crate::screen_size(&b.screen).0);
                b.input_mark = Some((history, rows, 0));
            },
            "the input mark is off the history or the screen",
        ),
        (
            |b| {
                let (rows, cols) = b.screen.size();
                let narrower = std::num::NonZeroU16::new(cols.get() - 1).unwrap();
                b.screen.to_mut().set_size(rows, narrower);
            },
            "a rewrap not taken",
        ),
        (
            |b| b.palette = Some(Cow::Owned(vec![None; 255])),
            "the palette is not 256 entries",
        ),
        (
            |b| b.palette = Some(Cow::Owned(vec![None; 257])),
            "the palette is not 256 entries",
        ),
        (
            |b| b.palette.as_mut().unwrap().to_mut()[3] = Some(MAX_RGB + 1),
            "a colour that is not RGB",
        ),
        (
            |b| b.cursor_colour = Some(MAX_RGB + 1),
            "a colour that is not RGB",
        ),
        (
            |b| b.palette_fg = Some(MAX_RGB + 1),
            "a colour that is not RGB",
        ),
        (
            |b| b.palette_bg = Some(u32::MAX),
            "a colour that is not RGB",
        ),
        (
            |b| b.kitty_flags.to_mut()[1] = vec![1; KITTY_STACK_LIMIT + 1],
            "a kitty flags stack over its limit",
        ),
        (
            |b| b.kitty_off = true,
            "kitty flags kept under kitty-keys off",
        ),
        (
            |b| b.asked_keys = MAX_MODIFY_OTHER_KEYS + 1,
            "a modifyOtherKeys level no program sets",
        ),
        (
            |b| b.modify_other_keys = MAX_MODIFY_OTHER_KEYS + 1,
            "a modifyOtherKeys level no program sets",
        ),
        (
            |b| (b.modify_other_keys, b.asked_keys) = (1, 2),
            "a modifyOtherKeys level no program sets",
        ),
        (
            |b| b.extended_keys = 3,
            "an extended-keys option there is not",
        ),
        (
            |b| b.cursor_style_option = MAX_DECSCUSR + 1,
            "a cursor-style option there is not",
        ),
        (
            |b| b.holds_sync = false,
            "a hold where synchronized output holds nothing",
        ),
        (
            |b| b.hold.as_mut().unwrap().1 = SYNC_TIMEOUT + Duration::from_millis(1),
            "a hold longer than the sync timeout",
        ),
        (
            |b| {
                let (rows, cols) = crate::screen_size(&b.screen);
                let frame = Frame::of(Emulator::new(rows + 1, cols, 0).screen(), None);
                b.hold.as_mut().unwrap().0 = Cow::Owned(frame);
            },
            "the held frame is not the screen's size",
        ),
    ];
    let e = busy();
    for &(change, why) in breaks {
        match refusal(&broken(&e, change)) {
            SnapshotError::Invalid(got) => assert_eq!(got, why),
            other => panic!("{why}: refused as {other}"),
        }
    }
    match refusal(&broken_v2(&e, |v2| v2.history_end += 1)) {
        SnapshotError::Invalid(got) => assert_eq!(got, "the history end is not the screen's"),
        other => panic!("history_end mismatch: refused as {other}"),
    }
}

#[test]
fn a_snapshot_of_another_kind_or_version_is_refused() {
    let good = busy().snapshot().unwrap();
    assert!(Emulator::from_snapshot(&good).is_ok());

    let mut bad = good.clone();
    bad[0] ^= 1;
    assert!(matches!(refusal(&bad), SnapshotError::NotASnapshot));
    assert!(matches!(refusal(b""), SnapshotError::NotASnapshot));

    let mut bad = good.clone();
    let next = SNAPSHOT_VERSION + 1;
    bad[MAGIC.len()..MAGIC.len() + 2].copy_from_slice(&next.to_le_bytes());
    assert!(matches!(refusal(&bad), SnapshotError::FormatVersion(v) if v == next));

    // Another vt1k: the same length, one byte apart, and another length.
    let at = MAGIC.len() + 3;
    let mut bad = good.clone();
    bad[at] ^= 1;
    assert!(matches!(refusal(&bad), SnapshotError::Vt1kVersion(_)));
    let mut bad = good[..at - 1].to_vec();
    bad.push(5);
    bad.extend(b"0.1.1");
    bad.extend(&good[at + vt1k::VERSION.len()..]);
    assert!(
        matches!(refusal(&bad), SnapshotError::Vt1kVersion(v) if v == "0.1.1"),
        "{}",
        refusal(&bad)
    );

    let mut bad = good.clone();
    bad.push(0);
    assert!(matches!(
        refusal(&bad),
        SnapshotError::Invalid("bytes follow the body")
    ));
}

/// Cut anywhere, a snapshot is refused, never misread: in the header for
/// the header's reason, in the body as a body that does not decode.
#[test]
fn every_cut_snapshot_is_refused() {
    let good = busy().snapshot().unwrap();
    let body_at = MAGIC.len() + 3 + vt1k::VERSION.len();
    for len in 0..good.len() {
        let got = refusal(&good[..len]);
        let ok = match len {
            l if l < MAGIC.len() => matches!(got, SnapshotError::NotASnapshot),
            l if l < body_at => matches!(got, SnapshotError::Invalid("the header is cut short")),
            _ => matches!(got, SnapshotError::Decode(_)),
        };
        assert!(ok, "cut at {len}: {got}");
    }
}
