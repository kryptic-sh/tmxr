//! Take DCS strings (`ESC P … ESC \`) out of a pane's output before `vt1k`
//! sees it, and screen's window-name strings (`ESC k … ESC \`) with them.
//!
//! vt1k has no DCS hook, and its parser ends a DCS at the first `ESC`. tmux's
//! passthrough (`ESC P tmux; …`, with every `ESC` inside doubled) would then
//! leak its payload onto the screen as text. The splitter runs in front of the
//! parser: ordinary bytes pass through, DCS strings are taken out whole even
//! when they span reads, and `tmux;` payloads come back with their `ESC`s
//! undoubled, ready to forward to the outer terminal. DECRQSS requests come
//! back too, for the emulator to answer; any other DCS is dropped.

/// Longest DCS string kept; a longer one (or one that never ends) is dropped
/// rather than buffered without bound. Large enough for inline images.
const MAX_DCS: usize = 32 * 1024 * 1024;

/// Prefix of tmux's passthrough DCS.
const PASSTHROUGH: &[u8] = b"tmux;";

const ESC: u8 = 0x1b;
/// CAN and SUB, which cancel a control string.
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    /// Saw `ESC` outside a DCS.
    Esc,
    /// Inside a DCS string, or a name string when `name` is set.
    Dcs,
    /// Saw `ESC` inside a DCS string.
    DcsEsc,
    /// Inside a DCS string that outgrew [`MAX_DCS`]; skipped to its end.
    Skip,
    SkipEsc,
}

/// A completed DCS string the splitter hands on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dcs {
    /// The payload of an `ESC P tmux; … ESC \`, its `ESC`s undoubled.
    Passthrough(Vec<u8>),
    /// A DECRQSS (`ESC P $ q … ESC \`): what follows its `q`, the setting
    /// asked for (` q` for the cursor's style).
    Decrqss(Vec<u8>),
}

/// One read, split.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Split {
    /// Everything but DCS strings, for the terminal parser.
    pub text: Vec<u8>,
    /// The DCS strings handed on, each with how much of `text` came before
    /// it: where in the output it was printed.
    pub strings: Vec<(usize, Dcs)>,
    /// The last completed `ESC k … ESC \` window name, as tmux's
    /// `input_exit_rename` takes it.
    pub rename: Option<Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct DcsSplitter {
    state: State,
    dcs: Vec<u8>,
    /// The string being collected is an `ESC k` name, not a DCS.
    name: bool,
}

impl DcsSplitter {
    /// Nothing is held: no `ESC` waiting for its next byte, and no string
    /// begun, so a fresh splitter reads what follows as this one would.
    pub fn is_idle(&self) -> bool {
        self.state == State::Ground && self.dcs.is_empty() && !self.name
    }

    pub fn split(&mut self, bytes: &[u8]) -> Split {
        let mut out = Split {
            text: Vec::with_capacity(bytes.len()),
            strings: Vec::new(),
            rename: None,
        };
        for &b in bytes {
            self.state = match (self.state, b) {
                (State::Ground, ESC) => State::Esc,
                (State::Ground, _) => {
                    out.text.push(b);
                    State::Ground
                }
                (State::Esc, _) => self.after_esc(b, &mut out),
                (State::Dcs, ESC) => State::DcsEsc,
                (State::Dcs, _) => self.keep(&[b]),
                // A name ends at its ESC, as tmux's (`input_exit_rename`
                // runs on leaving the string): `ESC \` is taken whole, and
                // any other byte is read as after a lone ESC.
                (State::DcsEsc, _) if self.name => {
                    out.rename = Some(std::mem::take(&mut self.dcs));
                    self.name = false;
                    match b {
                        b'\\' => State::Ground,
                        // The name's ESC is spent; this one starts afresh.
                        ESC => State::Esc,
                        _ => self.after_esc(b, &mut out),
                    }
                }
                // ESC \ (ST) ends the string.
                (State::DcsEsc, b'\\') => {
                    if self.name {
                        out.rename = Some(std::mem::take(&mut self.dcs));
                    } else if let Some(payload) = self.dcs.strip_prefix(PASSTHROUGH) {
                        let payload = Dcs::Passthrough(payload.to_vec());
                        out.strings.push((out.text.len(), payload));
                    } else if let Some(setting) = decrqss(&self.dcs) {
                        let request = Dcs::Decrqss(setting.to_vec());
                        out.strings.push((out.text.len(), request));
                    }
                    self.dcs.clear();
                    State::Ground
                }
                // A doubled ESC is one ESC of the payload.
                (State::DcsEsc, ESC) => self.keep(&[ESC]),
                // Any other ESC ends the string unfinished, as terminal
                // parsers do, and starts a sequence of its own; a passthrough
                // never contains one, since its ESCs are all doubled.
                (State::DcsEsc, _) => {
                    self.dcs.clear();
                    self.after_esc(b, &mut out)
                }
                (State::Skip, ESC) => State::SkipEsc,
                (State::Skip, _) => State::Skip,
                (State::SkipEsc, b'\\') => State::Ground,
                (State::SkipEsc, _) => State::Skip,
            };
        }
        out
    }

    /// The byte after an `ESC` that starts no string we are in: a DCS or a
    /// name begins, or the pair goes to the terminal parser.
    fn after_esc(&mut self, b: u8, out: &mut Split) -> State {
        match b {
            b'P' | b'k' => {
                self.dcs.clear();
                self.name = b == b'k';
                State::Dcs
            }
            ESC => {
                out.text.push(ESC);
                State::Esc
            }
            _ => {
                out.text.extend([ESC, b]);
                State::Ground
            }
        }
    }

    /// Append to the DCS being collected, or give up on an oversized one.
    fn keep(&mut self, bytes: &[u8]) -> State {
        if self.dcs.len() + bytes.len() > MAX_DCS {
            self.dcs = Vec::new();
            self.name = false;
            return State::Skip;
        }
        self.dcs.extend_from_slice(bytes);
        State::Dcs
    }
}

/// The setting a DCS string asks for if it is a DECRQSS, as tmux's
/// input_dcs_dispatch reads one: any parameters, then `$` as its one
/// intermediate and `q` as its final byte. One with a CAN or SUB in it was
/// cancelled, and tmux answers none.
fn decrqss(dcs: &[u8]) -> Option<&[u8]> {
    if dcs.iter().any(|&b| b == CAN || b == SUB) {
        return None;
    }
    let start = dcs.iter().position(|b| !(0x30..=0x3f).contains(b))?;
    dcs[start..].strip_prefix(b"$q")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_all(chunks: &[&[u8]]) -> Split {
        let mut s = DcsSplitter::default();
        let mut all = Split::default();
        for c in chunks {
            let part = s.split(c);
            let before = all.text.len();
            all.text.extend(part.text);
            all.strings
                .extend(part.strings.into_iter().map(|(at, d)| (before + at, d)));
            if part.rename.is_some() {
                all.rename = part.rename;
            }
        }
        all
    }

    #[test]
    fn ordinary_output_and_other_escapes_pass_through() {
        let bytes = b"hi \x1b[31mred\x1b[0m \x1b]0;title\x07 \x1b\x1b[A";
        let out = split_all(&[bytes]);
        assert_eq!(out.text, bytes);
        assert!(out.strings.is_empty());
    }

    #[test]
    fn tmux_passthrough_is_taken_out_with_escapes_undoubled() {
        let out = split_all(&[b"a\x1bPtmux;\x1b\x1b]52;c;aGk=\x07\x1b\\b"]);
        assert_eq!(out.text, b"ab");
        // After the "a" it followed.
        let payload = b"\x1b]52;c;aGk=\x07".to_vec();
        assert_eq!(out.strings, vec![(1, Dcs::Passthrough(payload))]);
    }

    #[test]
    fn a_dcs_split_across_reads_is_reassembled() {
        let whole: &[u8] = b"x\x1bPtmux;\x1b\x1b_Gf=100;AAAA\x1b\x1b\\\x1b\\y";
        let bytes: Vec<&[u8]> = whole.chunks(1).collect();
        let out = split_all(&bytes);
        assert_eq!(out, split_all(&[whole]));
        assert_eq!(out.text, b"xy");
        let payload = b"\x1b_Gf=100;AAAA\x1b\\".to_vec();
        assert_eq!(out.strings, vec![(1, Dcs::Passthrough(payload))]);
    }

    #[test]
    fn a_lone_escape_ends_an_unterminated_dcs() {
        let out = split_all(&[b"\x1bPtmux;half\x1b[31mred"]);
        assert_eq!(out.text, b"\x1b[31mred");
        assert!(out.strings.is_empty());
    }

    #[test]
    fn window_names_are_taken_out() {
        let out = split_all(&[b"a\x1bkvim\x1b\\b"]);
        assert_eq!(out.text, b"ab");
        assert_eq!(out.rename.as_deref(), Some(&b"vim"[..]));
        // Across reads, and the empty name too.
        let out = split_all(&[b"\x1bkfirst\x1b", b"\\\x1bk", b"\x1b\\"]);
        assert!(out.text.is_empty());
        let mut s = DcsSplitter::default();
        assert_eq!(s.split(b"\x1bkfirst\x1b").rename, None);
        assert_eq!(s.split(b"\\").rename.as_deref(), Some(&b"first"[..]));
        assert_eq!(s.split(b"\x1bk\x1b\\").rename.as_deref(), Some(&b""[..]));
        // A name ends at its ESC, as tmux's, the next byte read as after
        // one.
        let out = split_all(&[b"\x1bkvim\x1bmore"]);
        assert_eq!(out.rename.as_deref(), Some(&b"vim"[..]));
        assert_eq!(out.text, b"\x1bmore");
        let out = split_all(&[b"\x1bkvim\x1b\x1b[31mred"]);
        assert_eq!(out.rename.as_deref(), Some(&b"vim"[..]));
        assert_eq!(out.text, b"\x1b[31mred");
        // A name is never a passthrough, whatever it starts with.
        let out = split_all(&[b"\x1bktmux;x\x1b\\"]);
        assert!(out.strings.is_empty());
    }

    #[test]
    fn decrqss_requests_are_taken_out() {
        let out = split_all(&[b"a\x1bP$q q\x1b\\b\x1bP1$qm\x1b\\"]);
        assert_eq!(out.text, b"ab");
        assert_eq!(
            out.strings,
            vec![
                (1, Dcs::Decrqss(b" q".to_vec())),
                (2, Dcs::Decrqss(b"m".to_vec()))
            ]
        );
        // Another intermediate, or none, is not one.
        let out = split_all(&[b"\x1bP $q q\x1b\\\x1bPq q\x1b\\"]);
        assert!(out.strings.is_empty());
        // Cancelled by CAN or SUB, it asks nothing.
        let out = split_all(&[b"\x1bP$q \x18q\x1b\\\x1bP$q\x1a q\x1b\\"]);
        assert!(out.strings.is_empty());
    }

    #[test]
    fn other_dcs_strings_are_dropped() {
        let out = split_all(&[b"a\x1bP+q544e\x1b\\b"]);
        assert_eq!(out.text, b"ab");
        assert!(out.strings.is_empty());
    }

    #[test]
    fn an_oversized_dcs_is_skipped_to_its_end() {
        let mut s = DcsSplitter::default();
        s.split(b"\x1bPtmux;");
        let chunk = vec![b'x'; 1024 * 1024];
        for _ in 0..(MAX_DCS / chunk.len() + 1) {
            assert!(s.split(&chunk).text.is_empty());
        }
        assert!(s.dcs.capacity() < MAX_DCS, "buffer released");
        let out = s.split(b"\x1b\\after");
        assert_eq!(out.text, b"after");
        assert!(out.strings.is_empty());
    }

    #[test]
    fn it_is_idle_while_it_holds_nothing() {
        let mut s = DcsSplitter::default();
        assert!(s.is_idle());
        let cases: &[(&[u8], &[u8])] = &[
            (b"\x1b", b"[m"),
            (b"\x1bPtmux;x", b"\x1b\\"),
            (b"\x1bPtmux;x\x1b", b"\\"),
            (b"\x1bkname", b"\x1b\\"),
            (b"\x1bk", b"\x1b\\"),
        ];
        for &(held, rest) in cases {
            s.split(held);
            assert!(!s.is_idle(), "{held:?}");
            s.split(rest);
            assert!(s.is_idle(), "{held:?}");
        }
        // Skipping an oversized string to its end.
        s.state = State::Skip;
        assert!(!s.is_idle());
        s.split(b"\x1b\\");
        assert!(s.is_idle());
        // An oversized ESC k name clears `name` on entering Skip, so it is
        // idle again once its ST arrives.
        s.split(b"\x1bk");
        s.dcs.resize(MAX_DCS, b'x');
        s.split(b"x");
        assert_eq!(s.state, State::Skip);
        assert!(!s.is_idle());
        let out = s.split(b"\x1b\\after");
        assert_eq!(out.text, b"after");
        assert_eq!(out.rename, None);
        assert!(s.is_idle());
    }
}
