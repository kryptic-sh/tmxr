//! Writes the seeds of the `snapshot_load` and `snapshot_roundtrip`
//! targets, from the `emulator` target's seeds and the outputs below:
//!
//! ```sh
//! cargo run --manifest-path fuzz/Cargo.toml --example snapshot_seeds
//! ```
//!
//! The `snapshot_load` seeds are snapshots, so they go stale with the
//! format or with vt1k's version; the replay test fails when one no longer
//! loads, and this makes them again.

use std::num::NonZeroU16;
use std::path::Path;

use tmxr_term::Emulator;

/// The header bytes the `emulator` target's seeds start with.
const EMULATOR_HEADER: usize = 6;

/// The snapshot_roundtrip seeds' screen, before and after their resize.
const ROUNDTRIP_SIZE: (u8, u8) = (6, 12);
const ROUNDTRIP_RESIZED: (u8, u8) = (5, 8);
/// How much of their output goes in the first call, and after how much
/// more they are resized.
const ROUNDTRIP_FIRST_CALL: u8 = 7;
const ROUNDTRIP_RESIZE_AT: u8 = 40;

/// The panes the snapshot_load seeds are snapshots of: their size and
/// history limit, and the size every other one is resized to.
const LOAD_SIZE: (u16, u16, usize) = (5, 12, 6);
const LOAD_RESIZED: (u16, u16) = (4, 9);

/// What every snapshot_load seed has after the snapshot: output to go on
/// with, the alternate screen, a prompt and a hold.
const MORE_OUTPUT: &[u8] = b"\x1b[31mmore\r\n\x1b[?1049h\x1b]133;A\x07$ \x1b[?2026h";

/// Output for each corner of what a snapshot keeps.
const OUTPUTS: &[(&str, &[u8])] = &[
    (
        "prompts",
        b"\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07a b c\r\n\x1b]133;D\x07\x1b]133;A\x07$ cat f\r\n\
          \x1b]133;C\x07one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\n\x1b]133;A\x07$ \x1b]133;B\x07",
    ),
    (
        "kitty",
        b"\x1b[>1u\x1b[>5u\x1b[=3;2u\x1b[?u\x1b[?1049h\x1b[>3u\x1b[<1u\x1b[>31u\x1b[?1049l\x1b[<u\x1b[?u",
    ),
    (
        "palette",
        b"\x1b]4;1;red;2;#102030;200;rgb:01/02/03\x07\x1b]4;1;?\x07\x1b]4;5;?\x1b\\\x1b]104;2\x07\
          \x1b]10;#102030\x07\x1b]11;rgb:aa/bb/cc\x1b\\\x1b]12;blue\x07\x1b]10;?\x07\x1b]112\x07",
    ),
    (
        "sync",
        b"\x1b]8;id=1;https://a.example\x1b\\link\x1b]8;;\x1b\\ text\x1b[?2026h\x1b[H\x1b[2Jnew\
          \x1b[2;5H\x1b[?2026h\x1b[?2026$p\x1b[?2026l\x1b[?2026h",
    ),
    (
        "keys",
        b"\x1b[>4;2m\x1b[>4;1m\x1b[>4n\x1b[>4;2m\x1b[?1h\x1b=\x1b[?2004h\x1b[?1002h\x1b[?1006h",
    ),
    (
        "strings",
        b"a\x1bPtmux;\x1b\x1b]52;c;aGk=\x07\x1b\\b\x1bkvim\x1b\\c\x1bP$q q\x1b\\\x1bP+q544e\x1b\\\
          \x1b]52;c;aGk=\x07\x1b]0;vim; a.rs\x07\x1b]7;file://h/tmp\x07\x07",
    ),
    (
        "split_sequences",
        b"\x1b[3\x1b]4;1;re\x1b]10;\x1bPtmux;x\x1b\x1bk\xe6\x97\x1b[m\xe6\x97\xa5\x1b]0;t\x18ok\r\n",
    ),
    (
        "reset",
        b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\x1b]4;1;red\x07\x1b[>1u\x1b[?2004h\x1bcafter\x1b[?1049h\x1bc",
    ),
    (
        "every_sequence",
        b"a\xc3\xa9\xe6\x97\xa5\xff\x9b3\x90\x9c\xe2\x82A\xf0\x9f\x98\x1b[m\x1b7\x1b(B\x1b \x7f\x0aF\
          \x1b[31;1m\x1b[38:2::1:2:3m\x1b[ 1q\x1b[1?m\x1b[3\n1\x7fm\x1b[31\x18\x1b]0;x\x9c\x1b[m\
          \x1bPq#0\x07!\x1b\\\x1bXsos\x07\x9c\x1b\\\x1b^pm\x1b\\\x1b_G\x18\x1b_\x1b[mz",
    ),
];

fn main() {
    let fuzz = Path::new(env!("CARGO_MANIFEST_DIR"));
    let load = fuzz.join("seeds/snapshot_load");
    let roundtrip = fuzz.join("seeds/snapshot_roundtrip");
    std::fs::create_dir_all(&load).unwrap();
    std::fs::create_dir_all(&roundtrip).unwrap();

    let mut names: Vec<_> = std::fs::read_dir(fuzz.join("seeds/emulator"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut outputs: Vec<(String, Vec<u8>)> = names
        .into_iter()
        .map(|name| {
            let seed = std::fs::read(fuzz.join("seeds/emulator").join(&name)).unwrap();
            (name, seed[EMULATOR_HEADER..].to_vec())
        })
        .collect();
    outputs.extend(OUTPUTS.iter().map(|&(n, o)| (n.to_owned(), o.to_vec())));

    for (k, (name, output)) in outputs.iter().enumerate() {
        // With history, and each other option by turns. The target reads
        // a size from a byte as one more than it, and a resize's rows from
        // the high half of its byte.
        let options = 1 | [0, 2, 4, 8, 16, 32, 64][k % 7];
        let (rows, cols) = ROUNDTRIP_SIZE;
        let resized = (ROUNDTRIP_RESIZED.0 - 1) << 4 | (ROUNDTRIP_RESIZED.1 - 1);
        let mut seed = vec![
            rows - 1,
            cols - 1,
            options,
            ROUNDTRIP_FIRST_CALL,
            ROUNDTRIP_RESIZE_AT,
            resized,
        ];
        seed.extend_from_slice(output);
        std::fs::write(roundtrip.join(name), seed).unwrap();

        let mut e = pane(output);
        if k % 2 == 1 {
            e.resize(LOAD_RESIZED.0, LOAD_RESIZED.1);
        }
        std::fs::write(load.join(name), load_input(&e, name)).unwrap();
    }

    // A rewrap the emulator has not taken, which only a screen resized
    // behind its back holds: refused, as the next call would apply it to
    // lines the emulator never had.
    let mut e = pane(b"a long line that rewraps\r\nmore");
    e.screen_mut()
        .set_size(NonZeroU16::new(4).unwrap(), NonZeroU16::new(7).unwrap());
    std::fs::write(
        fuzz.join("regressions/snapshot_load/pending-rewrap"),
        load_input(&e, "pending-rewrap"),
    )
    .unwrap();
}

/// A pane fed `output`, idle and with its effects taken, as a snapshot
/// wants it.
fn pane(output: &[u8]) -> Emulator {
    let (rows, cols, history) = LOAD_SIZE;
    let mut e = Emulator::new(rows, cols, history);
    e.process(output);
    e.process(b"\x1b\\\x18");
    e.take_queries();
    e.take_bell();
    e.take_clipboard();
    e.take_passthrough();
    e.take_rename();
    e
}

/// A snapshot_load input: `e`'s snapshot after its length, then
/// [`MORE_OUTPUT`].
fn load_input(e: &Emulator, name: &str) -> Vec<u8> {
    let snapshot = e
        .snapshot()
        .unwrap_or_else(|err| panic!("{name}: no snapshot: {err}"));
    let len = u16::try_from(snapshot.len()).expect("a snapshot short enough to seed");
    let mut input = len.to_le_bytes().to_vec();
    input.extend(snapshot);
    input.extend_from_slice(MORE_OUTPUT);
    input
}
