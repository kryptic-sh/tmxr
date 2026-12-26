//! Pure, testable state machine for a pane holder's output ring, flow control,
//! and protocol session (`docs/pane-holders.md`).
//!
//! [`OutputRing`] is shared with `tmxr __holder`; [`HolderSession`] models the
//! holder's connection, ring, flow-control, and spawn/pipe lifecycle with a
//! stand-in terminal so unit tests and the `holder_session` fuzz target can
//! drive arbitrary [`ToHolder`] sequences without spawning real PTYs.

use std::collections::VecDeque;

use crate::holder::{
    FromHolder,
    HOLDER_PROTOCOL_VERSION,
    HolderCaps,
    ModesRecord,
    ToHolder,
};

/// Default output ring capacity in bytes (1 MiB).
pub const DEFAULT_RING_CAPACITY: usize = 1 << 20;

/// Largest piece of the ring sent in one [`FromHolder::Output`] on a
/// [`ToHolder::TakeFrom`].
const REPLAY_PIECE: usize = 64 * 1024;

/// A bounded, monotonically numbered output byte ring.
///
/// Bytes are numbered from 0. Pushing evicts the oldest bytes past `capacity`,
/// except that bytes at or after `keep_from` (used during `Going` upgrade
/// handoff) are never evicted.
#[derive(Debug, Clone)]
pub struct OutputRing {
    bytes: VecDeque<u8>,
    start: u64,
    capacity: usize,
}

impl Default for OutputRing {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_RING_CAPACITY)
    }
}

impl OutputRing {
    /// Create an empty ring retaining up to `capacity` newest bytes.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: VecDeque::new(),
            start: 0,
            capacity,
        }
    }

    /// Configured ring capacity in bytes.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Sequence number of the oldest byte retained in the ring.
    #[must_use]
    pub const fn start(&self) -> u64 {
        self.start
    }

    /// Number of bytes currently retained in the ring.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Returns `true` if the ring currently holds no bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Sequence number the next pushed byte will receive.
    #[must_use]
    pub fn next(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }

    /// Keep `data`, dropping the oldest bytes past `capacity` without ever
    /// evicting bytes at or after `keep_from`; returns the sequence number of
    /// `data`'s first byte.
    pub fn push(&mut self, data: &[u8], keep_from: Option<u64>) -> u64 {
        let number = self.next();
        self.bytes.extend(data);
        let excess = self.bytes.len().saturating_sub(self.capacity);
        let drain = match keep_from {
            Some(min_keep) => {
                let droppable = usize::try_from(min_keep.saturating_sub(self.start))
                    .unwrap_or(self.bytes.len());
                excess.min(droppable)
            }
            None => excess,
        };
        self.bytes.drain(..drain);
        self.start += drain as u64;
        number
    }

    /// Return the bytes from `number` on, or from the oldest kept if `number`
    /// has already been evicted, paired with the sequence number of the first
    /// returned byte.
    #[must_use]
    pub fn from(&self, number: u64) -> (u64, Vec<u8>) {
        let first = number.clamp(self.start, self.next());
        let skip = usize::try_from(first - self.start).unwrap_or(self.bytes.len());
        (first, self.bytes.range(skip..).copied().collect())
    }
}

/// Stand-in-terminal holder state machine driven by [`ToHolder`] messages and
/// synthetic program output.
#[derive(Debug)]
pub struct HolderSession {
    ring: OutputRing,
    connected: bool,
    taking_from: Option<u64>,
    token: Option<[u8; 16]>,
    negotiated_version: u16,
    orphan_timeout_ms: Option<u64>,
    going: Option<u64>,
    ack_seq: u64,
    modes: Option<(u64, ModesRecord)>,
    spawned: bool,
    spawn_id: u64,
    pane_id: u32,
    pid: Option<u32>,
    next_pid: u32,
    piping: bool,
    closed: bool,
}

impl HolderSession {
    /// Create a fresh holder session with a ring of `ring_capacity` bytes.
    #[must_use]
    pub fn new(ring_capacity: usize) -> Self {
        Self {
            ring: OutputRing::with_capacity(ring_capacity),
            connected: false,
            taking_from: None,
            token: None,
            negotiated_version: HOLDER_PROTOCOL_VERSION,
            orphan_timeout_ms: None,
            going: None,
            ack_seq: 0,
            modes: None,
            spawned: false,
            spawn_id: 0,
            pane_id: 0,
            pid: None,
            next_pid: 100,
            piping: false,
            closed: false,
        }
    }

    /// Access the output ring to inspect its bounds and invariants.
    #[must_use]
    pub const fn ring(&self) -> &OutputRing {
        &self.ring
    }

    /// Whether `Going` upgrade mode is currently active, and its snapshot seq.
    #[must_use]
    pub const fn going(&self) -> Option<u64> {
        self.going
    }

    /// Whether the session has been closed via [`ToHolder::Close`].
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Whether the PTY reader would pause under the holder's flow-control gate.
    #[must_use]
    pub fn should_pause(&self) -> bool {
        let cap = self.ring.capacity() as u64;
        if let Some(snapshot_seq) = self.going {
            return self.ring.next().saturating_sub(snapshot_seq) >= cap;
        }
        if self.connected {
            return self.ring.next().saturating_sub(self.ack_seq) >= cap;
        }
        false
    }

    /// Simulate the server disconnecting from the holder.
    pub fn disconnect(&mut self) {
        self.connected = false;
        self.taking_from = None;
    }

    /// Simulate the running pane program emitting `bytes` of output.
    ///
    /// Returns any [`FromHolder::Output`] message that would be sent to the
    /// connected server.
    pub fn push_output(&mut self, bytes: &[u8]) -> Option<FromHolder> {
        if bytes.is_empty() || !self.spawned || self.closed {
            return None;
        }
        let seq = self.ring.push(bytes, self.going);
        let from = self.taking_from?;
        if !self.connected {
            return None;
        }
        let end = seq + bytes.len() as u64;
        if end <= from {
            return None;
        }
        let skip = usize::try_from(from.saturating_sub(seq)).unwrap_or(bytes.len());
        Some(FromHolder::Output {
            seq: seq.max(from),
            bytes: bytes[skip..].to_vec(),
        })
    }

    /// Handle one [`ToHolder`] message and return the [`FromHolder`] responses
    /// emitted for it.
    pub fn handle(&mut self, msg: ToHolder) -> Vec<FromHolder> {
        if self.closed {
            return Vec::new();
        }
        if !self.connected {
            return match msg {
                ToHolder::Hello {
                    version,
                    caps,
                    token,
                    orphan_timeout_ms,
                } => {
                    if let Some(expected) = self.token
                        && token != expected
                    {
                        return vec![FromHolder::Error("invalid holder token".into())];
                    }
                    self.token = Some(token);
                    self.negotiated_version = version.min(HOLDER_PROTOCOL_VERSION);
                    let _ = caps.intersection(HolderCaps::NONE);
                    self.orphan_timeout_ms = orphan_timeout_ms;
                    self.connected = true;
                    self.taking_from = None;
                    vec![self.hello_msg()]
                }
                _ => vec![FromHolder::Error(
                    "unauthenticated connection: expected Hello".into(),
                )],
            };
        }

        match msg {
            ToHolder::Hello {
                version,
                caps,
                token,
                orphan_timeout_ms,
            } => {
                if let Some(expected) = self.token
                    && token != expected
                {
                    self.disconnect();
                    return vec![FromHolder::Error("invalid holder token".into())];
                }
                self.token = Some(token);
                self.negotiated_version = version.min(HOLDER_PROTOCOL_VERSION);
                let _ = caps.intersection(HolderCaps::NONE);
                self.orphan_timeout_ms = orphan_timeout_ms;
                vec![self.hello_msg()]
            }
            ToHolder::Spawn(req) => {
                self.spawned = true;
                self.spawn_id = req.spawn_id;
                self.pane_id = req.pane_id;
                self.next_pid = self.next_pid.wrapping_add(1).max(1);
                self.pid = Some(self.next_pid);
                self.modes = None;
                self.going = None;
                self.ack_seq = self.ack_seq.max(self.ring.next());
                vec![self.hello_msg()]
            }
            ToHolder::Input(_) | ToHolder::Resize { .. } | ToHolder::Signal(_) => Vec::new(),
            ToHolder::TakeFrom { seq } => {
                self.going = None;
                self.ack_seq = self.ack_seq.max(seq);
                let oldest = self.ring.start();
                let next = self.ring.next();
                let mut out = vec![FromHolder::TakeFromReply { oldest, next }];
                let (mut at, bytes) = self.ring.from(seq);
                for piece in bytes.chunks(REPLAY_PIECE) {
                    out.push(FromHolder::Output {
                        seq: at,
                        bytes: piece.to_vec(),
                    });
                    at += piece.len() as u64;
                }
                self.taking_from = Some(seq.max(next));
                out
            }
            ToHolder::Modes { seq, record } => {
                self.modes = Some((seq, record));
                Vec::new()
            }
            ToHolder::Ack { seq } => {
                self.ack_seq = self.ack_seq.max(seq);
                Vec::new()
            }
            ToHolder::Pipe(req) => {
                if req.argv.is_empty() {
                    self.piping = false;
                    vec![
                        FromHolder::Error("could not start pipe []: pipe command is empty".into()),
                        FromHolder::PipeEnded,
                    ]
                } else {
                    self.piping = true;
                    Vec::new()
                }
            }
            ToHolder::Unpipe => {
                self.piping = false;
                Vec::new()
            }
            ToHolder::Going { snapshot_seq } => {
                self.going = Some(snapshot_seq);
                Vec::new()
            }
            ToHolder::Close => {
                self.closed = true;
                self.piping = false;
                self.disconnect();
                Vec::new()
            }
        }
    }

    fn hello_msg(&self) -> FromHolder {
        FromHolder::Hello {
            version: self.negotiated_version,
            caps: HolderCaps::NONE,
            bundled_conpty: false,
            pid: self.pid,
            tty: None,
            spawn_id: self.spawn_id,
            pane_id: self.pane_id,
            ring_oldest: self.ring.start(),
            ring_next: self.ring.next(),
            modes: self.modes.clone(),
            piping: self.piping,
        }
    }
}
