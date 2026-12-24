//! The sequences the emulator makes itself rather than leave to vt1k,
//! split from a program's output: a full reset (`ESC c`), which clears the
//! palette the emulator keeps; the OSCs that set or ask for colours
//! (4, 104, and 10 / 11 / 12 `; ?`), whose answers end as the query did
//! and whose palette entries can be more than vt1k's parser hands on
//! (vte keeps 16 of an OSC's parameters); and OSC 52, a copy to the
//! clipboard, which can be longer than the OSC vte keeps.

/// The longest sequence held back waiting for its end; one longer is
/// passed on as it is.
const MAX_SEQUENCE: usize = 64;

/// The longest OSC 52 taken, counted after its `52;`: tmux's default
/// `input-buffer-size`. A longer one is dropped whole.
const MAX_CLIPBOARD_OSC: usize = 1 << 20;

/// The selections an OSC 52 may name.
const CLIPBOARD_SELECTIONS: &[u8] = b"cpqs01234567";

/// A stretch of program output, or one sequence in it the emulator makes
/// itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(Vec<u8>),
    /// `ESC c`, the terminal's full reset.
    Reset,
    /// `OSC 10`, `11` or `12` `; ?`: the program asks for the default
    /// foreground, background or cursor colour; `bel` if the query ended in
    /// a BEL (an answer ends as it did).
    ColourQuery {
        which: u8,
        bel: bool,
    },
    /// `OSC 4` (`osc` 4) or `OSC 104` and what follows its number, which
    /// set, ask for or reset palette entries; `bel` as for a colour query.
    Palette {
        osc: u16,
        body: Vec<u8>,
        bel: bool,
    },
}

/// Splits `ESC c`, the colour OSCs and OSC 52 out of the text. One split
/// across reads is held until its end arrives. In place of each OSC the text
/// is given an `ESC \`, so that a sequence cut off before it ends there.
#[derive(Debug, Default)]
pub struct ModeSplitter {
    pending: Vec<u8>,
    /// The OSC 52 being read.
    copying: Option<Copying>,
    /// The copies read and not yet taken.
    copies: Vec<(String, String)>,
}

/// An OSC 52 whose end has not come.
#[derive(Debug)]
enum Copying {
    /// What follows its `52;` so far.
    Taking(Vec<u8>),
    /// Longer than [`MAX_CLIPBOARD_OSC`]: skipped to its end.
    Skipping,
}

enum Scan {
    /// Not a sequence split here: its first `len` bytes are passed on.
    Other(usize),
    /// Cut off by the end of the input.
    Incomplete,
    /// `ESC c`.
    Reset,
    /// A colour query `len` bytes long.
    ColourQuery { len: usize, which: u8, bel: bool },
    /// An OSC 4 or 104 `len` bytes long.
    Palette {
        len: usize,
        osc: u16,
        body: Vec<u8>,
        bel: bool,
    },
    /// The `ESC ] 52 ;` an OSC 52 begins with, `len` bytes long.
    Clipboard { len: usize },
}

/// After `ESC ]`: an OSC asking for a colour (`10;?`, `11;?` or `12;?`, then
/// a BEL or `ESC \`), the start of one cut off, or `None` for any other.
fn scan_colour_query(rest: &[u8]) -> Option<Scan> {
    for (which, ask) in [(10, b"10;?"), (11, b"11;?"), (12, b"12;?")] {
        let k = rest.len().min(ask.len());
        if rest[..k] != ask[..k] {
            continue;
        }
        if k < ask.len() {
            return Some(Scan::Incomplete);
        }
        let len = 2 + ask.len();
        return match &rest[ask.len()..] {
            [] | [0x1b] => Some(Scan::Incomplete),
            [0x07, ..] => Some(Scan::ColourQuery {
                len: len + 1,
                which,
                bel: true,
            }),
            [0x1b, b'\\', ..] => Some(Scan::ColourQuery {
                len: len + 2,
                which,
                bel: false,
            }),
            _ => None,
        };
    }
    None
}

/// The longest OSC 4 or 104 split out; a longer one is passed on as it is
/// (and changes nothing).
const MAX_PALETTE_OSC: usize = 4096;

/// After `ESC ]`: an OSC 4 or 104 up to its BEL or `ESC \`, the start of
/// one cut off, or `None` for any other OSC (or one another control ends).
fn scan_palette(rest: &[u8]) -> Option<Scan> {
    let (osc, start) = match rest {
        [b'4'] | [b'1'] | [b'1', b'0'] | [b'1', b'0', b'4'] => return Some(Scan::Incomplete),
        [b'4', b';', ..] => (4, 2),
        [b'1', b'0', b'4', b';', ..] => (104, 4),
        [b'1', b'0', b'4', 0x07 | 0x1b, ..] => (104, 3),
        _ => return None,
    };
    for (i, &b) in rest.iter().enumerate().skip(start) {
        let (bel, len) = match (b, rest.get(i + 1)) {
            (0x07, _) => (true, i + 1),
            (0x1b, Some(b'\\')) => (false, i + 2),
            (0x1b, None) => return Some(Scan::Incomplete),
            (0x1b | 0x18 | 0x1a, _) => return None,
            _ => continue,
        };
        return Some(Scan::Palette {
            len: 2 + len,
            osc,
            body: rest[start..i].to_vec(),
            bel,
        });
    }
    (rest.len() < MAX_PALETTE_OSC).then_some(Scan::Incomplete)
}

/// After `ESC ]`: the start of an OSC 52, whole or cut off, or `None` for
/// any other OSC.
fn scan_clipboard(rest: &[u8]) -> Option<Scan> {
    const NUMBER: &[u8] = b"52;";
    let k = rest.len().min(NUMBER.len());
    (rest[..k] == NUMBER[..k]).then(|| {
        if k < NUMBER.len() {
            Scan::Incomplete
        } else {
            Scan::Clipboard {
                len: 2 + NUMBER.len(),
            }
        }
    })
}

/// What the OSC 52 with `body` after its `52;` copies, as `(selection,
/// base64 data)`; `None` for a query (`?`) or anything else, as vt1k reads
/// one.
fn parse_copy(body: &[u8]) -> Option<(String, String)> {
    let at = body.iter().position(|&b| b == b';')?;
    let (selection, data) = (&body[..at], &body[at + 1..]);
    let base64 = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    (selection.iter().all(|b| CLIPBOARD_SELECTIONS.contains(b)) && data.iter().all(base64)).then(
        || {
            (
                String::from_utf8_lossy(selection).into_owned(),
                String::from_utf8_lossy(data).into_owned(),
            )
        },
    )
}

/// What `bytes`, starting at an ESC, holds.
fn scan(bytes: &[u8]) -> Scan {
    match bytes {
        [_] => Scan::Incomplete,
        [_, b'c', ..] => Scan::Reset,
        // A CSI's parameters hold no ESC; vt1k reads it across reads.
        [_, b'[', ..] => Scan::Other(2),
        [_, b']', rest @ ..] => scan_colour_query(rest)
            .or_else(|| scan_palette(rest))
            .or_else(|| scan_clipboard(rest))
            .unwrap_or(Scan::Other(2)),
        // A string's body follows, and ends at a BEL or an `ESC \`.
        [_, b'P' | b'_' | b'^' | b'X', ..] => Scan::Other(2),
        // An escape: intermediates, then its final byte.
        _ => {
            for (i, &b) in bytes.iter().enumerate().skip(1) {
                match b {
                    0x20..=0x2f if i < MAX_SEQUENCE => {}
                    0x30..=0x7e => return Scan::Other(i + 1),
                    _ => return Scan::Other(1),
                }
            }
            Scan::Incomplete
        }
    }
}

/// Adds `bytes` to the text at the end of `pieces`.
fn push_text(pieces: &mut Vec<Piece>, bytes: &[u8]) {
    if let Some(Piece::Text(text)) = pieces.last_mut() {
        text.extend_from_slice(bytes);
    } else if !bytes.is_empty() {
        pieces.push(Piece::Text(bytes.to_vec()));
    }
}

impl ModeSplitter {
    /// `bytes`, after anything held from the last call, with each reset,
    /// colour OSC and OSC 52 split out, the copies of the last kept for
    /// [`ModeSplitter::take_clipboard`].
    pub fn split(&mut self, bytes: &[u8]) -> Vec<Piece> {
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut pieces = Vec::new();
        let mut i = 0;
        while i < input.len() {
            if self.copying.is_some() {
                i += self.copy(&input[i..]);
                continue;
            }
            let Some(esc) = input[i..].iter().position(|&b| b == 0x1b) else {
                push_text(&mut pieces, &input[i..]);
                break;
            };
            push_text(&mut pieces, &input[i..i + esc]);
            i += esc;
            let found = scan(&input[i..]);
            // Its ESC would have ended a sequence cut off before it, which
            // vt1k, not shown it, must still be told.
            if matches!(
                found,
                Scan::ColourQuery { .. } | Scan::Palette { .. } | Scan::Clipboard { .. }
            ) {
                push_text(&mut pieces, b"\x1b\\");
            }
            let len = match found {
                Scan::Incomplete => {
                    self.pending = input[i..].to_vec();
                    break;
                }
                Scan::Other(len) => {
                    push_text(&mut pieces, &input[i..i + len]);
                    len
                }
                Scan::Reset => {
                    pieces.push(Piece::Reset);
                    2
                }
                Scan::ColourQuery { len, which, bel } => {
                    pieces.push(Piece::ColourQuery { which, bel });
                    len
                }
                Scan::Palette {
                    len,
                    osc,
                    body,
                    bel,
                } => {
                    pieces.push(Piece::Palette { osc, body, bel });
                    len
                }
                Scan::Clipboard { len } => {
                    self.copying = Some(Copying::Taking(Vec::new()));
                    len
                }
            };
            i += len;
        }
        pieces
    }

    /// Takes `bytes` into the OSC 52 being read, up to its end: a BEL, or
    /// an ESC, CAN or SUB, at which vte ends an OSC too and which stay in
    /// the text (where an `ESC \` does nothing). Returns how many bytes it
    /// took.
    fn copy(&mut self, bytes: &[u8]) -> usize {
        let end = bytes
            .iter()
            .position(|&b| matches!(b, 0x07 | 0x18 | 0x1a | 0x1b));
        if let Some(Copying::Taking(body)) = &mut self.copying {
            // The other controls are no part of the string, as vte has
            // it, so base64 wrapped into lines arrives whole.
            let part = &bytes[..end.unwrap_or(bytes.len())];
            body.extend(part.iter().filter(|&&b| b >= b' '));
            if body.len() > MAX_CLIPBOARD_OSC {
                self.copying = Some(Copying::Skipping);
            }
        }
        let Some(end) = end else {
            return bytes.len();
        };
        if let Some(Copying::Taking(body)) = self.copying.take() {
            self.copies.extend(parse_copy(&body));
        }
        end + usize::from(bytes[end] == 0x07)
    }

    /// The OSC 52 copies read since the last call, each as `(selection,
    /// base64 data)`.
    pub fn take_clipboard(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.copies)
    }

    /// Nothing is held waiting for its end.
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty() && self.copying.is_none()
    }

    /// Whatever is held waiting for its end, given up; an unfinished OSC 52
    /// is dropped.
    pub fn flush(&mut self) -> Vec<u8> {
        self.copying = None;
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of `pieces` with the switches left out.
    fn text(pieces: Vec<Piece>) -> Vec<u8> {
        pieces
            .into_iter()
            .filter_map(|p| match p {
                Piece::Text(t) => Some(t),
                Piece::Reset | Piece::ColourQuery { .. } | Piece::Palette { .. } => None,
            })
            .flatten()
            .collect()
    }

    /// What the text is given in place of an OSC split out of it.
    fn st() -> Piece {
        Piece::Text(b"\x1b\\".to_vec())
    }

    #[test]
    fn it_is_idle_while_it_holds_nothing() {
        let mut f = ModeSplitter::default();
        assert!(f.is_idle());
        for (held, rest) in [(&b"\x1b"[..], &b"c"[..]), (b"\x1b]4;1;re", b"d\x07")] {
            f.split(held);
            assert!(!f.is_idle(), "{held:?}");
            f.split(rest);
            assert!(f.is_idle(), "{held:?}");
        }
        f.split(b"\x1b]10;?");
        f.flush();
        assert!(f.is_idle());
    }

    #[test]
    fn palette_oscs_split_out_whole() {
        let mut f = ModeSplitter::default();
        assert_eq!(
            f.split(b"\x1b]4;1;red\x07\x1b]104\x1b\\"),
            vec![
                st(),
                Piece::Palette {
                    osc: 4,
                    body: b"1;red".to_vec(),
                    bel: true
                },
                st(),
                Piece::Palette {
                    osc: 104,
                    body: Vec::new(),
                    bel: false
                },
            ]
        );
        // Cut off, it waits for its end.
        assert_eq!(f.split(b"\x1b]10"), vec![]);
        assert_eq!(f.split(b"4;2;3"), vec![]);
        assert_eq!(
            f.split(b"\x07"),
            vec![
                st(),
                Piece::Palette {
                    osc: 104,
                    body: b"2;3".to_vec(),
                    bel: true
                }
            ]
        );
        // OSC 1 (a title) and OSC 40 are not palette ones.
        let other = b"\x1b]1;x\x07\x1b]40;y\x07";
        assert_eq!(text(f.split(other)), other);
    }

    #[test]
    fn colour_queries_split_out_with_their_ending() {
        let mut f = ModeSplitter::default();
        assert_eq!(
            f.split(b"a\x1b]11;?\x07b\x1b]10;?\x1b\\"),
            vec![
                Piece::Text(b"a\x1b\\".to_vec()),
                Piece::ColourQuery {
                    which: 11,
                    bel: true
                },
                Piece::Text(b"b\x1b\\".to_vec()),
                Piece::ColourQuery {
                    which: 10,
                    bel: false
                },
            ]
        );
        // Cut off, it waits for its end.
        assert_eq!(f.split(b"\x1b]1"), vec![]);
        assert_eq!(f.split(b"2;?\x1b"), vec![]);
        assert_eq!(
            f.split(b"\\"),
            vec![
                st(),
                Piece::ColourQuery {
                    which: 12,
                    bel: false
                }
            ]
        );
        // Other OSCs, a colour set among them, stay as they are.
        let other = b"\x1b]11;#000000\x07\x1b]10;?x\x07\x1b]0;t\x07";
        assert_eq!(text(f.split(other)), other);
    }

    #[test]
    fn a_reset_splits_out_and_other_sequences_stay() {
        let mut f = ModeSplitter::default();
        assert_eq!(
            f.split(b"a\x1b[?1049h\x1bcb"),
            vec![
                Piece::Text(b"a\x1b[?1049h".to_vec()),
                Piece::Reset,
                Piece::Text(b"b".to_vec()),
            ]
        );
        let other = b"\x1b[?25h\x1b[2J\x1b]0;t\x07\x1b[5 q\x1b[3;5r\x1bP+q\x1b\\";
        assert_eq!(text(f.split(other)), other);
    }

    #[test]
    fn a_long_copy_is_taken_whole_however_the_reads_fall() {
        // Far past what vte keeps of an OSC, wrapped into lines as
        // `base64` writes it.
        let line = "QUJD".repeat(19);
        let data = line.repeat(100);
        let wrapped = format!("{line}\n").repeat(100);
        for end in ["\x07", "\x1b\\"] {
            let output = format!("a\x1b]52;c;{wrapped}{end}b");
            for read in [1, 7, 4096, output.len()] {
                let mut f = ModeSplitter::default();
                let mut kept = Vec::new();
                for chunk in output.as_bytes().chunks(read) {
                    kept.extend(text(f.split(chunk)));
                }
                assert_eq!(f.take_clipboard(), [("c".to_owned(), data.clone())]);
                // Its own `ESC \` stays, and does nothing by itself.
                let own = end.strip_prefix('\x07').unwrap_or(end);
                assert_eq!(kept, format!("a\x1b\\{own}b").into_bytes(), "{read}");
                assert!(f.is_idle(), "{read}");
            }
        }
    }

    #[test]
    fn only_a_copy_is_taken_from_an_osc_52() {
        let mut f = ModeSplitter::default();
        assert_eq!(
            text(f.split(b"\x1b]52;c;?\x07\x1b]52;x;aGk=\x07\x1b]52;c;a b\x07z")),
            b"\x1b\\\x1b\\\x1b\\z"
        );
        assert!(f.take_clipboard().is_empty());
        // An empty selection, and another OSC that only begins like one.
        assert_eq!(
            text(f.split(b"\x1b]52;;aGk=\x07\x1b]5;x\x07")),
            b"\x1b\\\x1b]5;x\x07"
        );
        assert_eq!(f.take_clipboard(), [(String::new(), "aGk=".to_owned())]);
    }

    #[test]
    fn a_copy_past_the_cap_is_dropped_whole() {
        let mut f = ModeSplitter::default();
        let fits = "A".repeat(MAX_CLIPBOARD_OSC - "c;".len());
        f.split(format!("\x1b]52;c;{fits}\x07").as_bytes());
        assert_eq!(f.take_clipboard(), [("c".to_owned(), fits.clone())]);
        f.split(format!("\x1b]52;c;{fits}A").as_bytes());
        assert!(!f.is_idle());
        // The rest of it is no text either; what follows it is.
        assert_eq!(text(f.split(b"AAAA\x07b\x1b]52;c;aGk=\x07")), b"b\x1b\\");
        assert_eq!(f.take_clipboard(), [("c".to_owned(), "aGk=".to_owned())]);
    }

    #[test]
    fn a_sequence_split_across_reads_is_held() {
        let mut f = ModeSplitter::default();
        assert_eq!(text(f.split(b"x\x1b")), b"x");
        assert_eq!(f.split(b"]11;"), vec![]);
        assert_eq!(
            f.split(b"?\x07y"),
            vec![
                st(),
                Piece::ColourQuery {
                    which: 11,
                    bel: true
                },
                Piece::Text(b"y".to_vec()),
            ]
        );
        // A CSI cut off passes as it comes; vt1k reads it across reads.
        assert_eq!(text(f.split(b"\x1b[")), b"\x1b[");
        assert_eq!(text(f.split(b"2J")), b"2J");
        assert_eq!(text(f.split(b"\x1b]1")), b"");
        assert_eq!(f.flush(), b"\x1b]1");
    }
}
