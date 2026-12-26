//! Frozen cross-version control frame (`TMXC`).
//!
//! Read and written before [`crate::Hello`] when a client asks a server
//! speaking a different [`crate::PROTOCOL_VERSION`] to upgrade or shut down
//! (`docs/pane-holders.md`).
//!
//! Normal client frames start with a 4-byte little-endian `u32` length capped
//! at [`crate::codec::MAX_FRAME`] (`16 MiB`, so byte 3 is at most `0x01`).
//! [`CONTROL_MAGIC`] (`b"TMXC"`) has byte 3 = `0x43`, so the server's
//! connection reader distinguishes a control frame from a normal `ClientMsg`
//! on the very first 4 bytes without changing [`crate::PROTOCOL_VERSION`], and
//! pre-`TMXC` servers reject it immediately as an oversized length before
//! allocating.
//!
//! Wire layout (frozen at [`CONTROL_VERSION`] = 1):
//! - Request ([`ControlOp`]):
//!   - `CONTROL_MAGIC` (`[u8; 4]`: `b"TMXC"`)
//!   - `CONTROL_VERSION` (`u16` little-endian: `1`)
//!   - opcode (`u8`):
//!     - `1`: `Upgrade { client_protocol: u32 }` (followed by 4-byte LE `u32`)
//!     - `2`: `KillServer` (no payload)
//! - Reply ([`ControlReply`]):
//!   - `CONTROL_MAGIC` (`[u8; 4]`: `b"TMXC"`)
//!   - `CONTROL_VERSION` (`u16` little-endian: `1`)
//!   - status (`u8`):
//!     - `0`: `Ok` (no payload)
//!     - `1`: `Refused(String)` (followed by 2-byte LE `u16` byte length,
//!       capped at [`MAX_CONTROL_REASON`], and UTF-8 bytes)

use std::io::{
    self,
    Read,
    Write,
};

/// Fixed 4-byte magic prefix for frozen control frames.
pub const CONTROL_MAGIC: [u8; 4] = *b"TMXC";

/// Frozen control frame format version.
pub const CONTROL_VERSION: u16 = 1;

/// Maximum byte length of a [`ControlReply::Refused`] reason string.
pub const MAX_CONTROL_REASON: usize = 4096;

const OP_UPGRADE: u8 = 1;
const OP_KILL_SERVER: u8 = 2;

const REPLY_OK: u8 = 0;
const REPLY_REFUSED: u8 = 1;

/// Errors returned while encoding or decoding a frozen control frame.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("i/o: {0}")]
    Io(#[from] io::Error),
    #[error("bad control frame magic: {0:02x?}")]
    BadMagic([u8; 4]),
    #[error("unsupported control frame version: {0}")]
    UnsupportedVersion(u16),
    #[error("unknown control opcode: {0}")]
    UnknownOp(u8),
    #[error("unknown control reply status: {0}")]
    UnknownReply(u8),
    #[error("control refusal reason of {0} bytes exceeds the {MAX_CONTROL_REASON}-byte limit")]
    ReasonTooLong(usize),
    #[error("control refusal reason is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
}

/// Cross-version control request sent from a client to a running server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlOp {
    /// Ask the server to save state, put holders into `Going` mode, detach
    /// attached clients with a reattach `exec`, and exit cleanly for an
    /// upwards-only upgrade to `client_protocol`.
    Upgrade { client_protocol: u32 },
    /// Ask the server to close all pane holders cleanly and exit.
    KillServer,
}

/// Reply sent from the server to a [`ControlOp`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlReply {
    /// Request accepted and initiated.
    Ok,
    /// Request refused (for example, non-owner peer, downgrade attempt, or
    /// `pane-holders` disabled).
    Refused(String),
}

/// Write a frozen [`ControlOp`] frame and flush `w`.
pub fn write_control_op<W: Write>(w: &mut W, op: &ControlOp) -> Result<(), ControlError> {
    let mut frame = Vec::with_capacity(11);
    frame.extend_from_slice(&CONTROL_MAGIC);
    frame.extend_from_slice(&CONTROL_VERSION.to_le_bytes());
    match *op {
        ControlOp::Upgrade { client_protocol } => {
            frame.push(OP_UPGRADE);
            frame.extend_from_slice(&client_protocol.to_le_bytes());
        }
        ControlOp::KillServer => {
            frame.push(OP_KILL_SERVER);
        }
    }
    w.write_all(&frame)?;
    w.flush()?;
    Ok(())
}

/// Read a complete frozen [`ControlOp`] frame (including [`CONTROL_MAGIC`]).
pub fn read_control_op<R: Read>(r: &mut R) -> Result<ControlOp, ControlError> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if magic != CONTROL_MAGIC {
        return Err(ControlError::BadMagic(magic));
    }
    read_control_op_after_magic(r)
}

/// Read the remainder of a frozen [`ControlOp`] frame after [`CONTROL_MAGIC`]
/// has already been read from `r`.
pub fn read_control_op_after_magic<R: Read>(r: &mut R) -> Result<ControlOp, ControlError> {
    let mut header = [0u8; 3];
    r.read_exact(&mut header)?;
    let version = u16::from_le_bytes([header[0], header[1]]);
    if version != CONTROL_VERSION {
        return Err(ControlError::UnsupportedVersion(version));
    }
    match header[2] {
        OP_UPGRADE => {
            let mut proto = [0u8; 4];
            r.read_exact(&mut proto)?;
            Ok(ControlOp::Upgrade {
                client_protocol: u32::from_le_bytes(proto),
            })
        }
        OP_KILL_SERVER => Ok(ControlOp::KillServer),
        other => Err(ControlError::UnknownOp(other)),
    }
}

/// Write a frozen [`ControlReply`] frame and flush `w`.
pub fn write_control_reply<W: Write>(w: &mut W, reply: &ControlReply) -> Result<(), ControlError> {
    let mut frame = Vec::with_capacity(16);
    frame.extend_from_slice(&CONTROL_MAGIC);
    frame.extend_from_slice(&CONTROL_VERSION.to_le_bytes());
    match reply {
        ControlReply::Ok => {
            frame.push(REPLY_OK);
        }
        ControlReply::Refused(reason) => {
            let bytes = reason.as_bytes();
            if bytes.len() > MAX_CONTROL_REASON {
                return Err(ControlError::ReasonTooLong(bytes.len()));
            }
            let len =
                u16::try_from(bytes.len()).map_err(|_| ControlError::ReasonTooLong(bytes.len()))?;
            frame.push(REPLY_REFUSED);
            frame.extend_from_slice(&len.to_le_bytes());
            frame.extend_from_slice(bytes);
        }
    }
    w.write_all(&frame)?;
    w.flush()?;
    Ok(())
}

/// Read a frozen [`ControlReply`] frame.
pub fn read_control_reply<R: Read>(r: &mut R) -> Result<ControlReply, ControlError> {
    let mut header = [0u8; 7];
    r.read_exact(&mut header)?;
    let magic = [header[0], header[1], header[2], header[3]];
    if magic != CONTROL_MAGIC {
        return Err(ControlError::BadMagic(magic));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != CONTROL_VERSION {
        return Err(ControlError::UnsupportedVersion(version));
    }
    match header[6] {
        REPLY_OK => Ok(ControlReply::Ok),
        REPLY_REFUSED => {
            let mut len_bytes = [0u8; 2];
            r.read_exact(&mut len_bytes)?;
            let len = usize::from(u16::from_le_bytes(len_bytes));
            if len > MAX_CONTROL_REASON {
                return Err(ControlError::ReasonTooLong(len));
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body)?;
            let reason = String::from_utf8(body)?;
            Ok(ControlReply::Refused(reason))
        }
        other => Err(ControlError::UnknownReply(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_magic_never_collides_with_normal_frame_length() {
        let as_len = u32::from_le_bytes(CONTROL_MAGIC) as usize;
        assert!(
            as_len > crate::codec::MAX_FRAME,
            "CONTROL_MAGIC ({as_len}) must exceed MAX_FRAME ({})",
            crate::codec::MAX_FRAME
        );
    }

    /// Golden wire-byte test: the frozen control frame layout must NEVER
    /// change incompatibly across `PROTOCOL_VERSION` bumps.
    #[test]
    fn golden_control_wire_bytes() {
        let mut upgrade = Vec::new();
        write_control_op(
            &mut upgrade,
            &ControlOp::Upgrade {
                client_protocol: 0x1122_3344,
            },
        )
        .unwrap();
        assert_eq!(
            upgrade,
            [b'T', b'M', b'X', b'C', 1, 0, 1, 0x44, 0x33, 0x22, 0x11]
        );
        assert_eq!(
            read_control_op(&mut upgrade.as_slice()).unwrap(),
            ControlOp::Upgrade {
                client_protocol: 0x1122_3344,
            }
        );
        assert_eq!(
            read_control_op_after_magic(&mut &upgrade[4..]).unwrap(),
            ControlOp::Upgrade {
                client_protocol: 0x1122_3344,
            }
        );

        let mut kill = Vec::new();
        write_control_op(&mut kill, &ControlOp::KillServer).unwrap();
        assert_eq!(kill, [b'T', b'M', b'X', b'C', 1, 0, 2]);
        assert_eq!(
            read_control_op(&mut kill.as_slice()).unwrap(),
            ControlOp::KillServer
        );
        assert_eq!(
            read_control_op_after_magic(&mut &kill[4..]).unwrap(),
            ControlOp::KillServer
        );

        let mut ok = Vec::new();
        write_control_reply(&mut ok, &ControlReply::Ok).unwrap();
        assert_eq!(ok, [b'T', b'M', b'X', b'C', 1, 0, 0]);
        assert_eq!(
            read_control_reply(&mut ok.as_slice()).unwrap(),
            ControlReply::Ok
        );

        let mut refused = Vec::new();
        write_control_reply(&mut refused, &ControlReply::Refused("no".into())).unwrap();
        assert_eq!(refused, [b'T', b'M', b'X', b'C', 1, 0, 1, 2, 0, b'n', b'o']);
        assert_eq!(
            read_control_reply(&mut refused.as_slice()).unwrap(),
            ControlReply::Refused("no".into())
        );
    }

    #[test]
    fn control_frame_validation_errors() {
        let err = read_control_op(&mut b"NOPE\x01\x00\x02".as_slice()).unwrap_err();
        assert!(
            matches!(err, ControlError::BadMagic([b'N', b'O', b'P', b'E'])),
            "{err}"
        );

        let err = read_control_op(&mut b"TMXC\x02\x00\x02".as_slice()).unwrap_err();
        assert!(matches!(err, ControlError::UnsupportedVersion(2)), "{err}");

        let err = read_control_op(&mut b"TMXC\x01\x00\x7f".as_slice()).unwrap_err();
        assert!(matches!(err, ControlError::UnknownOp(0x7f)), "{err}");

        let err = read_control_reply(&mut b"TMXC\x01\x00\x7f".as_slice()).unwrap_err();
        assert!(matches!(err, ControlError::UnknownReply(0x7f)), "{err}");

        let long = "x".repeat(MAX_CONTROL_REASON + 1);
        let err = write_control_reply(&mut Vec::new(), &ControlReply::Refused(long)).unwrap_err();
        assert!(matches!(err, ControlError::ReasonTooLong(_)), "{err}");

        let mut bad_len = vec![b'T', b'M', b'X', b'C', 1, 0, 1];
        bad_len.extend_from_slice(&((MAX_CONTROL_REASON + 1) as u16).to_le_bytes());
        let err = read_control_reply(&mut bad_len.as_slice()).unwrap_err();
        assert!(matches!(err, ControlError::ReasonTooLong(_)), "{err}");

        let bad_utf8 = [b'T', b'M', b'X', b'C', 1, 0, 1, 2, 0, 0xff, 0xfe];
        let err = read_control_reply(&mut bad_utf8.as_slice()).unwrap_err();
        assert!(matches!(err, ControlError::InvalidUtf8(_)), "{err}");
    }
}
