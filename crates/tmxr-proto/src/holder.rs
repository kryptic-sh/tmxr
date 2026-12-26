//! Versioned wire protocol between the tmxr server and a pane holder
//! (`tmxr __holder`, see `docs/pane-holders.md`).
//!
//! Every frame starts with a 10-byte fixed header:
//! - [`HOLDER_MAGIC`] (4 bytes: `b"TMXH"`)
//! - protocol version (little-endian `u16`, currently [`HOLDER_PROTOCOL_VERSION`])
//! - body length (little-endian `u32`, capped at [`MAX_HOLDER_FRAME`])
//!
//! followed by a `postcard`-encoded [`ToHolder`] or [`FromHolder`] message.
//! Because `postcard` cannot skip unknown fields, no existing message layout
//! ever changes: protocol extensions are new messages negotiated via
//! [`HolderCaps`] or a new [`HOLDER_PROTOCOL_VERSION`].

use std::io::{
    self,
    Read,
    Write,
};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{
    Deserialize,
    Serialize,
};

pub use crate::holder_state::{
    DEFAULT_RING_CAPACITY,
    HolderSession,
    OutputRing,
};

/// Fixed 4-byte magic prefix for every holder protocol frame.
pub const HOLDER_MAGIC: [u8; 4] = *b"TMXH";

/// Current holder protocol version.
///
/// Holders outlive server upgrades, so a server may meet holders older or newer
/// than itself; each side speaks the lower of the two versions.
pub const HOLDER_PROTOCOL_VERSION: u16 = 1;

/// Largest frame body either side accepts. A length above this is rejected
/// before allocating, so a corrupt or hostile peer cannot force an unbounded
/// allocation.
pub const MAX_HOLDER_FRAME: usize = 16 << 20;

/// Size of the fixed frame header: 4-byte magic + 2-byte version + 4-byte length.
const HEADER_LEN: usize = 4 + 2 + 4;

/// Errors returned while encoding or decoding holder protocol frames.
#[derive(Debug, thiserror::Error)]
pub enum HolderProtoError {
    #[error("i/o: {0}")]
    Io(#[from] io::Error),
    #[error("bad holder frame magic: {0:02x?}")]
    BadMagic([u8; 4]),
    #[error("unsupported holder protocol version: {0}")]
    UnsupportedVersion(u16),
    #[error("holder frame of {0} bytes exceeds the {MAX_HOLDER_FRAME}-byte limit")]
    TooLarge(usize),
    #[error("malformed holder message: {0}")]
    Decode(#[from] postcard::Error),
    #[error("trailing {0} byte(s) after holder message")]
    TrailingBytes(usize),
}

/// Bitflag capabilities exchanged in `Hello` messages.
///
/// Bits are allocated as optional extensions are introduced; unknown bits are
/// ignored by older peers when computing the intersection of supported
/// capabilities.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HolderCaps(pub u64);

impl HolderCaps {
    /// No optional capabilities set.
    pub const NONE: Self = Self(0);

    /// Construct from raw capability bits.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Raw capability bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Returns `true` if no capability bits are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if all bits in `other` are set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Bitwise union of two capability sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Bitwise intersection of two capability sets.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

impl From<HolderCaps> for u64 {
    fn from(caps: HolderCaps) -> Self {
        caps.0
    }
}

impl From<u64> for HolderCaps {
    fn from(bits: u64) -> Self {
        Self(bits)
    }
}

/// Signal sent from the server to the pane program via its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HolderSignal {
    /// SIGHUP on Unix; graceful termination / close on Windows.
    Hangup,
    /// SIGKILL on Unix; `TerminateProcess` on Windows.
    Kill,
}

/// Parameters for starting (or respawning) a pane's program inside a holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Program and arguments; empty runs the default shell.
    pub argv: Vec<String>,
    /// Working directory; `None` inherits the holder's.
    pub cwd: Option<PathBuf>,
    /// Environment variables to set for the child.
    pub env: Vec<(String, String)>,
    /// Environment variables to remove from the child's environment.
    pub unset_env: Vec<String>,
    /// Initial terminal width in columns.
    pub cols: u16,
    /// Initial terminal height in rows.
    pub rows: u16,
    /// Initial terminal pixel width (`TIOCSWINSZ`), 0 when unavailable.
    pub pixel_width: u16,
    /// Initial terminal pixel height (`TIOCSWINSZ`), 0 when unavailable.
    pub pixel_height: u16,
    /// Start `argv` as a login shell (Unix).
    pub login_shell: bool,
    /// Monotonic spawn identifier assigned by the server.
    pub spawn_id: u64,
    /// Pane identifier (`%<pane_id>`).
    pub pane_id: u32,
}

/// Parameters for starting a `pipe-pane` child process inside a holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipeRequest {
    /// Pipe command and arguments (already format-expanded by the server).
    pub argv: Vec<String>,
    /// Working directory for the pipe child; `None` inherits the holder's.
    pub cwd: Option<PathBuf>,
    /// Environment variables for the pipe child.
    pub env: Vec<(String, String)>,
    /// Forward pane output to the pipe child's stdin (`-O`, default when neither
    /// `-O` nor `-I` is passed).
    pub out: bool,
    /// Forward the pipe child's stdout to the pane as input (`-I`).
    pub input: bool,
}

/// Input-affecting terminal modes mirrored from the server's emulator to the
/// holder so a post-crash replay restores them even if the sequences that set
/// them scrolled out of the output ring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModesRecord {
    pub bracketed_paste: bool,
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub focus_events: bool,
    /// Mouse reporting mode (maps to `vt1k::MouseProtocolMode`).
    pub mouse_mode: u8,
    /// Mouse coordinate encoding (maps to `vt1k::MouseProtocolEncoding`).
    pub mouse_encoding: u8,
    pub alternate_screen: bool,
    /// xterm `modifyOtherKeys` level (`0..=2`).
    pub modify_other_keys: u8,
    /// Kitty keyboard protocol flags stack for the main screen.
    pub kitty_flags_main: Vec<u8>,
    /// Kitty keyboard protocol flags stack for the alternate screen.
    pub kitty_flags_alt: Vec<u8>,
}

/// Messages sent from the server to a pane holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToHolder {
    /// First message on every connection to authenticate and negotiate version
    /// and capabilities.
    Hello {
        version: u16,
        caps: HolderCaps,
        /// Server ownership token; a new server presents the same token to take
        /// over a holder from an older or hung server.
        token: [u8; 16],
        /// Optional timeout (in milliseconds) after which an orphaned holder
        /// terminates its program (`pane-holder-timeout`); `None` waits forever.
        orphan_timeout_ms: Option<u64>,
    },
    /// Start or respawn the pane program in a fresh pseudo-terminal.
    Spawn(SpawnRequest),
    /// Raw input bytes to write to the pane's pseudo-terminal.
    Input(Vec<u8>),
    /// Resize the pane's pseudo-terminal.
    Resize {
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    },
    /// Deliver a signal to the pane program.
    Signal(HolderSignal),
    /// Request output from the ring starting at byte sequence `seq` (or from
    /// the ring's oldest retained byte if `seq` was already evicted), followed
    /// by live output.
    TakeFrom { seq: u64 },
    /// Record the latest input-affecting emulator modes as of output sequence
    /// `seq`.
    Modes { seq: u64, record: ModesRecord },
    /// Acknowledge output up to (exclusive of) sequence `seq` for flow control.
    Ack { seq: u64 },
    /// Start piping pane I/O to/from a child process (`pipe-pane`).
    Pipe(PipeRequest),
    /// Stop any active `pipe-pane` child.
    Unpipe,
    /// Server is exiting for an upgrade: retain everything from `snapshot_seq`
    /// onwards and pause reading the terminal rather than dropping bytes.
    Going { snapshot_seq: u64 },
    /// Pane is being closed: end the program and exit the holder.
    Close,
}

/// Messages sent from a pane holder to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromHolder {
    /// Reply to [`ToHolder::Hello`], reporting holder capabilities and current
    /// pane state.
    Hello {
        version: u16,
        caps: HolderCaps,
        /// Whether this holder runs with the bundled `conpty.dll` on Windows.
        bundled_conpty: bool,
        /// Current child process id, if running.
        pid: Option<u32>,
        /// Pseudo-terminal slave device path (Unix), if available.
        tty: Option<String>,
        /// Spawn identifier of the current program.
        spawn_id: u64,
        /// Pane identifier.
        pane_id: u32,
        /// Sequence number of the oldest byte retained in the output ring.
        ring_oldest: u64,
        /// Sequence number the next byte written by the program will receive.
        ring_next: u64,
        /// Most recent modes record and its sequence number, if any.
        modes: Option<(u64, ModesRecord)>,
        /// Whether a `pipe-pane` child is currently running.
        piping: bool,
    },
    /// Reply to [`ToHolder::TakeFrom`], reporting the ring bounds at the point
    /// streaming begins so the server can detect gaps.
    TakeFromReply { oldest: u64, next: u64 },
    /// Output bytes from the program, the first byte numbered `seq`.
    Output { seq: u64, bytes: Vec<u8> },
    /// The pseudo-terminal output stream reached EOF.
    Eof,
    /// The pane program exited.
    Exited {
        code: Option<u32>,
        signal: Option<i32>,
    },
    /// The active `pipe-pane` child exited.
    PipeEnded,
    /// A request failed (for example, `Spawn` could not launch its program);
    /// the holder remains alive.
    Error(String),
}

/// Encode `msg` and write it as one versioned holder frame.
pub fn write_holder_msg<W: Write, T: Serialize>(
    w: &mut W,
    msg: &T,
) -> Result<(), HolderProtoError> {
    let body = postcard::to_stdvec(msg)?;
    if body.len() > MAX_HOLDER_FRAME {
        return Err(HolderProtoError::TooLarge(body.len()));
    }
    let len = u32::try_from(body.len()).map_err(|_| HolderProtoError::TooLarge(body.len()))?;
    let mut frame = Vec::with_capacity(HEADER_LEN + body.len());
    frame.extend_from_slice(&HOLDER_MAGIC);
    frame.extend_from_slice(&HOLDER_PROTOCOL_VERSION.to_le_bytes());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&body);
    w.write_all(&frame)?;
    w.flush()?;
    Ok(())
}

/// Read one versioned holder frame and decode it.
///
/// `Ok(None)` indicates a clean end of stream between frames; an end of stream
/// inside a header or body is an error. Magic, version, and frame length cap
/// are checked before allocating the body buffer.
pub fn read_holder_msg<R: Read, T: DeserializeOwned>(
    r: &mut R,
) -> Result<Option<T>, HolderProtoError> {
    let mut header = [0u8; HEADER_LEN];
    let mut filled = 0;
    while filled < header.len() {
        match r.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }

    let magic: [u8; 4] = [header[0], header[1], header[2], header[3]];
    if magic != HOLDER_MAGIC {
        return Err(HolderProtoError::BadMagic(magic));
    }

    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != HOLDER_PROTOCOL_VERSION {
        return Err(HolderProtoError::UnsupportedVersion(version));
    }

    let len = u32::from_le_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if len > MAX_HOLDER_FRAME {
        return Err(HolderProtoError::TooLarge(len));
    }

    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;

    let (msg, rest) = postcard::take_from_bytes(&body)?;
    if !rest.is_empty() {
        return Err(HolderProtoError::TrailingBytes(rest.len()));
    }
    Ok(Some(msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_modes() -> ModesRecord {
        ModesRecord {
            bracketed_paste: true,
            app_cursor: true,
            app_keypad: false,
            focus_events: true,
            mouse_mode: 3,
            mouse_encoding: 2,
            alternate_screen: false,
            modify_other_keys: 2,
            kitty_flags_main: vec![1, 5],
            kitty_flags_alt: vec![3],
        }
    }

    fn sample_to_holder() -> Vec<ToHolder> {
        vec![
            ToHolder::Hello {
                version: HOLDER_PROTOCOL_VERSION,
                caps: HolderCaps::NONE,
                token: [
                    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76,
                    0x54, 0x32, 0x10,
                ],
                orphan_timeout_ms: Some(30_000),
            },
            ToHolder::Spawn(SpawnRequest {
                argv: vec!["/bin/sh".into(), "-l".into()],
                cwd: Some(PathBuf::from("/home/u")),
                env: vec![
                    ("TERM".into(), "xterm-256color".into()),
                    ("TMXR_PANE".into(), "%1".into()),
                ],
                unset_env: vec!["OLD_VAR".into()],
                cols: 80,
                rows: 24,
                pixel_width: 800,
                pixel_height: 480,
                login_shell: true,
                spawn_id: 7,
                pane_id: 1,
            }),
            ToHolder::Input(b"echo hi\r".to_vec()),
            ToHolder::Resize {
                cols: 120,
                rows: 40,
                pixel_width: 1200,
                pixel_height: 800,
            },
            ToHolder::Signal(HolderSignal::Hangup),
            ToHolder::Signal(HolderSignal::Kill),
            ToHolder::TakeFrom { seq: 1024 },
            ToHolder::Modes {
                seq: 2048,
                record: sample_modes(),
            },
            ToHolder::Ack { seq: 4096 },
            ToHolder::Pipe(PipeRequest {
                argv: vec!["cat".into()],
                cwd: Some(PathBuf::from("/tmp")),
                env: vec![("PIPE_ENV".into(), "1".into())],
                out: true,
                input: false,
            }),
            ToHolder::Unpipe,
            ToHolder::Going { snapshot_seq: 8192 },
            ToHolder::Close,
        ]
    }

    fn sample_from_holder() -> Vec<FromHolder> {
        vec![
            FromHolder::Hello {
                version: HOLDER_PROTOCOL_VERSION,
                caps: HolderCaps::NONE,
                bundled_conpty: false,
                pid: Some(4242),
                tty: Some("/dev/pts/3".into()),
                spawn_id: 7,
                pane_id: 1,
                ring_oldest: 0,
                ring_next: 4096,
                modes: Some((2048, sample_modes())),
                piping: true,
            },
            FromHolder::TakeFromReply {
                oldest: 512,
                next: 4096,
            },
            FromHolder::Output {
                seq: 512,
                bytes: b"\x1b[H\x1b[2Jhello".to_vec(),
            },
            FromHolder::Eof,
            FromHolder::Exited {
                code: Some(0),
                signal: None,
            },
            FromHolder::Exited {
                code: None,
                signal: Some(15),
            },
            FromHolder::PipeEnded,
            FromHolder::Error("spawn failed: not found".into()),
        ]
    }

    #[test]
    fn every_holder_message_round_trips_through_one_stream() {
        let mut buf = Vec::new();
        for m in sample_to_holder() {
            write_holder_msg(&mut buf, &m).unwrap();
        }
        let mut r = buf.as_slice();
        for want in sample_to_holder() {
            let got: ToHolder = read_holder_msg(&mut r).unwrap().unwrap();
            assert_eq!(got, want);
        }
        assert!(read_holder_msg::<_, ToHolder>(&mut r).unwrap().is_none());

        let mut buf = Vec::new();
        for m in sample_from_holder() {
            write_holder_msg(&mut buf, &m).unwrap();
        }
        let mut r = buf.as_slice();
        for want in sample_from_holder() {
            let got: FromHolder = read_holder_msg(&mut r).unwrap().unwrap();
            assert_eq!(got, want);
        }
        assert!(read_holder_msg::<_, FromHolder>(&mut r).unwrap().is_none());
    }

    /// Golden wire bytes for v1: any change to the frame header or any wire
    /// type changes this digest, which must come with a new protocol version
    /// (and a new version's golden test — never silently mutating v1).
    #[test]
    fn holder_wire_format_v1_is_pinned() {
        let mut buf = Vec::new();
        for m in sample_to_holder() {
            write_holder_msg(&mut buf, &m).unwrap();
        }
        for m in sample_from_holder() {
            write_holder_msg(&mut buf, &m).unwrap();
        }
        assert_eq!(
            HOLDER_PROTOCOL_VERSION, 1,
            "update the golden digest when adding a new protocol version"
        );
        assert_eq!(
            fnv1a(&buf),
            GOLDEN_V1,
            "holder v1 wire format changed: never alter existing v1 layouts"
        );
    }

    const GOLDEN_V1: u64 = 9_724_827_042_323_659_500;

    /// FNV-1a 64-bit, matching `codec::tests::fnv1a`.
    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut frame = Vec::new();
        frame.extend_from_slice(b"NOPE");
        frame.extend_from_slice(&HOLDER_PROTOCOL_VERSION.to_le_bytes());
        frame.extend_from_slice(&0u32.to_le_bytes());
        let err = read_holder_msg::<_, ToHolder>(&mut frame.as_slice()).unwrap_err();
        assert!(
            matches!(err, HolderProtoError::BadMagic(m) if m == *b"NOPE"),
            "{err}"
        );
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let mut frame = Vec::new();
        frame.extend_from_slice(&HOLDER_MAGIC);
        frame.extend_from_slice(&99u16.to_le_bytes());
        frame.extend_from_slice(&0u32.to_le_bytes());
        let err = read_holder_msg::<_, ToHolder>(&mut frame.as_slice()).unwrap_err();
        assert!(
            matches!(err, HolderProtoError::UnsupportedVersion(99)),
            "{err}"
        );
    }

    #[test]
    fn oversized_length_is_rejected_before_allocating() {
        let mut frame = Vec::new();
        frame.extend_from_slice(&HOLDER_MAGIC);
        frame.extend_from_slice(&HOLDER_PROTOCOL_VERSION.to_le_bytes());
        frame.extend_from_slice(&u32::MAX.to_le_bytes());
        let err = read_holder_msg::<_, FromHolder>(&mut frame.as_slice()).unwrap_err();
        assert!(matches!(err, HolderProtoError::TooLarge(_)), "{err}");
    }

    #[test]
    fn oversized_write_is_rejected() {
        let msg = ToHolder::Input(vec![0u8; MAX_HOLDER_FRAME + 1]);
        let mut buf = Vec::new();
        let err = write_holder_msg(&mut buf, &msg).unwrap_err();
        assert!(
            matches!(err, HolderProtoError::TooLarge(n) if n > MAX_HOLDER_FRAME),
            "{err}"
        );
        assert!(buf.is_empty());
    }

    #[test]
    fn truncated_frame_is_an_error_not_eof() {
        let mut buf = Vec::new();
        write_holder_msg(&mut buf, &FromHolder::Eof).unwrap();
        // Truncated inside body.
        let truncated_body = &buf[..buf.len() - 1];
        let err = read_holder_msg::<_, FromHolder>(&mut &truncated_body[..]).unwrap_err();
        assert!(matches!(err, HolderProtoError::Io(_)), "{err}");

        // Truncated inside header.
        let truncated_header = &buf[..5];
        let err = read_holder_msg::<_, FromHolder>(&mut &truncated_header[..]).unwrap_err();
        assert!(matches!(err, HolderProtoError::Io(_)), "{err}");
    }

    #[test]
    fn trailing_garbage_in_frame_is_rejected() {
        let mut body = postcard::to_stdvec(&ToHolder::Close).unwrap();
        body.extend_from_slice(&[0xde, 0xad]);
        let mut frame = Vec::new();
        frame.extend_from_slice(&HOLDER_MAGIC);
        frame.extend_from_slice(&HOLDER_PROTOCOL_VERSION.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        let err = read_holder_msg::<_, ToHolder>(&mut frame.as_slice()).unwrap_err();
        assert!(matches!(err, HolderProtoError::TrailingBytes(2)), "{err}");
    }

    #[test]
    fn holder_caps_bit_ops() {
        let a = HolderCaps::from_bits(1 << 0);
        let b = HolderCaps::from_bits(1 << 2);
        let both = a.union(b);
        assert!(HolderCaps::NONE.is_empty());
        assert!(!both.is_empty());
        assert!(both.contains(a));
        assert!(both.contains(b));
        assert_eq!(both.intersection(a), a);
        assert_eq!(u64::from(both), (1 << 0) | (1 << 2));
        assert_eq!(HolderCaps::from((1 << 0) | (1 << 2)), both);
    }
}
