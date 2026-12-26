//! A pane's terminal I/O backend: either a direct in-process [`Pty`] (default)
//! or a detached `tmxr __holder` process ([`HolderClient`], when `pane-holders`
//! is enabled).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{
    Path,
    PathBuf,
};
use std::sync::mpsc::Sender;
use std::sync::{
    Arc,
    Condvar,
    Mutex,
};
use std::thread::JoinHandle;
use std::time::{
    Duration,
    Instant,
};

use interprocess::local_socket::Stream;
use tmxr_proto::holder::{
    FromHolder,
    HOLDER_PROTOCOL_VERSION,
    HolderCaps,
    HolderSignal,
    ModesRecord,
    PipeRequest,
    SpawnRequest,
    ToHolder,
    read_holder_msg,
    write_holder_msg,
};
use tmxr_proto::socket::{
    Endpoint,
    verify_peer_is_owner,
};
use tmxr_term::{
    Emulator,
    Pty,
    PtyEvent,
};

use crate::model::PaneId;
use crate::output::OutputQueue;
use crate::server::Event;

/// Hidden subcommand a pane holder runs as: `tmxr __holder <ENDPOINT>`.
const HOLDER_ARG: &str = "__holder";

/// How long the server waits for a newly spawned holder to bind and accept.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Delay between connection retries while waiting for a new holder to listen.
const CONNECT_RETRY: Duration = Duration::from_millis(10);

/// Maximum outbound frames queued for a holder's writer thread before dropping
/// a non-blocking send.
const HOLDER_WRITE_QUEUE: usize = 512;

/// Maximum total queued `ToHolder::Input` bytes before dropping a non-blocking
/// send, so a stalled holder cannot grow server memory unboundedly.
const HOLDER_WRITE_BYTES: usize = 1024 * 1024;

/// Maximum byte size of a single coalesced `ToHolder::Input` frame.
const MAX_COALESCED_INPUT: usize = 64 * 1024;

/// How long [`HolderClient::close`] waits to enqueue and flush `ToHolder::Close`
/// on the writer thread before giving up.
const CLOSE_FLUSH_LIMIT: Duration = Duration::from_secs(1);

/// Terminal backend for a pane.
pub enum PaneIo {
    /// Direct in-process PTY (zero overhead, default when `pane-holders` is off).
    Direct(Pty),
    /// Out-of-process pane holder (`tmxr __holder`).
    Holder(HolderClient),
}

impl PaneIo {
    /// An empty pane with no program (`split-window -I`, `display-message -I`).
    pub fn empty() -> Self {
        Self::Direct(Pty::empty())
    }

    /// True for an empty pane (no program).
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Direct(pty) => pty.is_empty(),
            Self::Holder(_) => false,
        }
    }

    /// True if this pane is backed by a `tmxr __holder` process.
    pub const fn is_holder(&self) -> bool {
        matches!(self, Self::Holder(_))
    }

    /// Endpoint of the pane's holder process, if holder-backed.
    pub fn holder_endpoint(&self) -> Option<&Endpoint> {
        match self {
            Self::Direct(_) => None,
            Self::Holder(holder) => Some(holder.endpoint()),
        }
    }

    /// Output byte sequence number last consumed by the server for this pane,
    /// if holder-backed.
    pub const fn consumed_seq(&self) -> Option<u64> {
        match self {
            Self::Direct(_) => None,
            Self::Holder(holder) => Some(holder.consumed_seq()),
        }
    }

    /// Write input bytes to the pane's terminal without blocking the server.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Direct(pty) => pty.write(bytes),
            Self::Holder(holder) => holder.write(bytes),
        }
    }

    /// Resize the pane's terminal (including pixel dimensions).
    pub fn resize(
        &self,
        rows: u16,
        cols: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> io::Result<()> {
        match self {
            Self::Direct(pty) => pty.resize(rows, cols, pixel_width, pixel_height),
            Self::Holder(holder) => holder.resize(rows, cols, pixel_width, pixel_height),
        }
    }

    /// End the pane's program (and close the holder when holder-backed).
    pub fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Direct(pty) => pty.kill(),
            Self::Holder(holder) => holder.close(),
        }
    }

    /// Notify a holder-backed pane that the server is exiting for an upgrade
    /// (`ToHolder::Going`) and detach without closing the holder (no-op for
    /// direct PTYs).
    pub fn going_and_detach(&mut self, snapshot_seq: u64) -> io::Result<()> {
        match self {
            Self::Direct(_) => Ok(()),
            Self::Holder(holder) => holder.going_and_detach(snapshot_seq),
        }
    }

    /// Send a signal to a holder-backed pane's program (no-op for direct PTYs).
    pub fn signal(&self, sig: HolderSignal) -> io::Result<()> {
        match self {
            Self::Direct(_) => Ok(()),
            Self::Holder(holder) => holder.signal(sig),
        }
    }

    /// Start a `pipe-pane` child inside a holder-backed pane.
    pub fn start_pipe(&mut self, req: PipeRequest) -> io::Result<()> {
        match self {
            Self::Direct(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "pane is not backed by a holder",
            )),
            Self::Holder(holder) => holder.start_pipe(req),
        }
    }

    /// Stop any active `pipe-pane` child inside a holder-backed pane (no-op
    /// for direct PTYs).
    pub fn stop_pipe(&mut self) -> io::Result<()> {
        match self {
            Self::Direct(_) => Ok(()),
            Self::Holder(holder) => holder.stop_pipe(),
        }
    }

    /// Process id of the pane's root program.
    pub fn pid(&self) -> Option<u32> {
        match self {
            Self::Direct(pty) => pty.pid(),
            Self::Holder(holder) => holder.pid(),
        }
    }

    /// Slave terminal device path (Unix), if known.
    pub fn tty_name(&self) -> Option<PathBuf> {
        match self {
            Self::Direct(pty) => pty.tty_name(),
            Self::Holder(holder) => holder.tty_name().map(PathBuf::from),
        }
    }

    /// Whether the pane's terminal runs the bundled ConPTY on Windows (or
    /// supports passthrough on Unix).
    pub fn bundled_conpty(&self) -> bool {
        match self {
            Self::Direct(_) => tmxr_term::emulator::passthrough_supported(),
            Self::Holder(holder) => holder.bundled_conpty(),
        }
    }

    /// Foreground process name for this pane (`#{pane_current_command}`).
    pub fn foreground_command(&self) -> Option<String> {
        match self {
            Self::Direct(pty) => tmxr_term::process::foreground_command(pty),
            Self::Holder(holder) => holder
                .pid()
                .and_then(tmxr_term::process::foreground_command_by_pid),
        }
    }

    /// Foreground process name using a shared [`tmxr_term::process::Processes`]
    /// snapshot.
    pub fn foreground_command_with(
        &self,
        processes: &tmxr_term::process::Processes,
    ) -> Option<String> {
        match self {
            Self::Direct(pty) => processes.foreground_command(pty),
            Self::Holder(holder) => holder
                .pid()
                .and_then(|pid| processes.foreground_command_by_pid(pid)),
        }
    }

    /// Foreground process command-line arguments for this pane.
    pub fn foreground_args(&self) -> Option<Vec<String>> {
        match self {
            Self::Direct(pty) => tmxr_term::process::foreground_args(pty),
            Self::Holder(holder) => holder
                .pid()
                .and_then(tmxr_term::process::foreground_args_by_pid),
        }
    }

    /// Working directory of this pane's foreground process.
    pub fn current_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Direct(pty) => tmxr_term::process::current_dir(pty),
            Self::Holder(holder) => holder
                .pid()
                .and_then(tmxr_term::process::current_dir_by_pid),
        }
    }

    /// Acknowledge replayed output up to `end_seq` (no-op for direct PTYs).
    pub fn note_consumed_to(&mut self, end_seq: u64) {
        if let Self::Holder(holder) = self {
            holder.note_consumed_to(end_seq);
        }
    }

    /// Acknowledge `len` bytes of live output and mirror any input-affecting
    /// mode changes to the holder (no-op for direct PTYs).
    pub fn note_live_consumed(&mut self, len: u64, emu: &Emulator) {
        if let Self::Holder(holder) = self {
            holder.note_live_consumed(len, emu);
        }
    }
}

struct ToHolderQueueState {
    queue: VecDeque<ToHolder>,
    queued_bytes: usize,
    closed: bool,
}

enum TryPushError {
    Full(Box<ToHolder>),
    Closed,
}

/// Bounded outbound queue for [`HolderClient`]'s writer thread.
///
/// Adjacent `Input`, `Ack`, and `Resize` frames are coalesced at the tail of
/// the queue without reordering across other frame types, so bursts of 1-byte
/// keystrokes or flow-control updates cannot exhaust the frame limit.
#[derive(Clone)]
struct ToHolderQueue {
    inner: Arc<(Mutex<ToHolderQueueState>, Condvar)>,
}

impl ToHolderQueue {
    fn new() -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(ToHolderQueueState {
                    queue: VecDeque::new(),
                    queued_bytes: 0,
                    closed: false,
                }),
                Condvar::new(),
            )),
        }
    }

    fn msg_bytes(msg: &ToHolder) -> usize {
        match msg {
            ToHolder::Input(bytes) => bytes.len(),
            _ => 0,
        }
    }

    fn try_push_locked(
        state: &mut ToHolderQueueState,
        msg: ToHolder,
        max_frames: usize,
        max_bytes: usize,
    ) -> Result<(), TryPushError> {
        if state.closed {
            return Err(TryPushError::Closed);
        }

        match (state.queue.back_mut(), msg) {
            (Some(ToHolder::Input(prev)), ToHolder::Input(bytes))
                if prev.len().saturating_add(bytes.len()) <= MAX_COALESCED_INPUT =>
            {
                if state.queued_bytes.saturating_add(bytes.len()) > max_bytes {
                    return Err(TryPushError::Full(Box::new(ToHolder::Input(bytes))));
                }
                prev.extend_from_slice(&bytes);
                state.queued_bytes += bytes.len();
                Ok(())
            }
            (Some(ToHolder::Ack { seq: prev }), ToHolder::Ack { seq }) => {
                *prev = (*prev).max(seq);
                Ok(())
            }
            (
                Some(ToHolder::Resize {
                    cols: prev_cols,
                    rows: prev_rows,
                    pixel_width: prev_pw,
                    pixel_height: prev_ph,
                }),
                ToHolder::Resize {
                    cols,
                    rows,
                    pixel_width,
                    pixel_height,
                },
            ) => {
                *prev_cols = cols;
                *prev_rows = rows;
                *prev_pw = pixel_width;
                *prev_ph = pixel_height;
                Ok(())
            }
            (_, msg) => {
                let add_bytes = Self::msg_bytes(&msg);
                if state.queue.len() >= max_frames
                    || state.queued_bytes.saturating_add(add_bytes) > max_bytes
                {
                    return Err(TryPushError::Full(Box::new(msg)));
                }
                state.queued_bytes += add_bytes;
                state.queue.push_back(msg);
                Ok(())
            }
        }
    }

    fn try_push(&self, msg: ToHolder) -> io::Result<()> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        match Self::try_push_locked(&mut state, msg, HOLDER_WRITE_QUEUE, HOLDER_WRITE_BYTES) {
            Ok(()) => {
                cvar.notify_all();
                Ok(())
            }
            Err(TryPushError::Full(_)) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "holder write queue full",
            )),
            Err(TryPushError::Closed) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "holder writer exited",
            )),
        }
    }

    fn push_final_and_close(
        &self,
        mut msg: ToHolder,
        deadline: Instant,
        timeout_msg: &'static str,
    ) -> io::Result<()> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match Self::try_push_locked(&mut state, msg, HOLDER_WRITE_QUEUE, HOLDER_WRITE_BYTES) {
                Ok(()) => {
                    state.closed = true;
                    cvar.notify_all();
                    return Ok(());
                }
                Err(TryPushError::Closed) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "holder writer exited",
                    ));
                }
                Err(TryPushError::Full(m)) => {
                    msg = *m;
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        state.queue.clear();
                        state.queued_bytes = 0;
                        state.closed = true;
                        cvar.notify_all();
                        return Err(io::Error::new(io::ErrorKind::WouldBlock, timeout_msg));
                    };
                    let (guard, _) = cvar
                        .wait_timeout(state, remaining)
                        .unwrap_or_else(|e| e.into_inner());
                    state = guard;
                }
            }
        }
    }

    fn pop(&self) -> Option<ToHolder> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(msg) = state.queue.pop_front() {
                let removed = Self::msg_bytes(&msg);
                state.queued_bytes = state.queued_bytes.saturating_sub(removed);
                cvar.notify_all();
                return Some(msg);
            }
            if state.closed {
                return None;
            }
            state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        cvar.notify_all();
    }

    fn abort(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.queue.clear();
        state.queued_bytes = 0;
        state.closed = true;
        cvar.notify_all();
    }
}

/// Client connection to a detached `tmxr __holder` process for one pane.
pub struct HolderClient {
    pane_id: PaneId,
    endpoint: Endpoint,
    stream: Arc<Stream>,
    tx: Option<ToHolderQueue>,
    writer: Option<JoinHandle<()>>,
    pid: Option<u32>,
    tty: Option<String>,
    bundled_conpty: bool,
    piping: bool,
    consumed_seq: u64,
    last_modes: ModesRecord,
}

impl Drop for HolderClient {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            tx.close();
        }
    }
}

/// Result of reconnecting to an already-running `tmxr __holder` process
/// ([`HolderClient::connect_existing`]).
pub struct AdoptedHolder {
    pub client: HolderClient,
    pub ring_oldest: u64,
    pub ring_next: u64,
    pub modes: Option<(u64, ModesRecord)>,
    pub piping: bool,
    pub spawn_id: u64,
    /// True when the requested `from_seq` was absent, ahead of `ring_next`, or
    /// already evicted from the holder's ring (`ring_oldest > from_seq`), so
    /// the server must discard any snapshot and replay into a fresh emulator.
    pub needs_fresh_emulator: bool,
}

impl HolderClient {
    /// Connect to a running `tmxr __holder` at `endpoint`, verify owner peer
    /// credentials, authenticate with `token`, request output from `from_seq`
    /// (or `0` when no usable snapshot sequence is available), and start the
    /// reader/writer threads.
    ///
    /// Bytes in `[from_seq.max(oldest)..next)` arrive as `Event::HolderReplay`
    /// (no side effects) and bytes `>= next` arrive as live `Event::PtyOutput`.
    #[allow(clippy::too_many_arguments)]
    pub fn connect_existing(
        endpoint: &Endpoint,
        token: [u8; 16],
        pane_id: PaneId,
        spawn_id: u64,
        from_seq: Option<u64>,
        orphan_timeout_ms: Option<u64>,
        output: Arc<OutputQueue>,
        events: Sender<Event>,
    ) -> Result<AdoptedHolder, String> {
        let stream = endpoint
            .connect()
            .map_err(|e| format!("could not connect to pane holder: {e}"))?;
        verify_peer_is_owner(&stream)
            .map_err(|e| format!("holder peer verification failed: {e}"))?;

        let stream = Arc::new(stream);
        let hello = ToHolder::Hello {
            version: HOLDER_PROTOCOL_VERSION,
            caps: HolderCaps::NONE,
            token,
            orphan_timeout_ms,
        };
        write_holder_msg(&mut &*stream, &hello)
            .map_err(|e| format!("holder Hello write failed: {e}"))?;
        let info = read_hello_or_error(&mut &*stream, "adopt Hello")?;

        let (request_seq, mut needs_fresh_emulator) = match from_seq {
            Some(seq) if seq >= info.ring_oldest && seq <= info.ring_next => (seq, false),
            _ => (0, true),
        };

        let result = (|| -> Result<AdoptedHolder, String> {
            write_holder_msg(&mut &*stream, &ToHolder::TakeFrom { seq: request_seq })
                .map_err(|e| format!("holder TakeFrom write failed: {e}"))?;
            let (oldest, next, pipe_ended) = read_take_from_reply(&mut &*stream)?;
            if let Some(seq) = from_seq
                && oldest > seq
            {
                needs_fresh_emulator = true;
            }

            let consumed_seq = oldest.max(request_seq).min(next);
            let (tx, writer) =
                start_io_threads(pane_id, spawn_id, Arc::clone(&stream), next, output, events)?;

            let last_modes = info
                .modes
                .as_ref()
                .map(|(_, m)| m.clone())
                .unwrap_or_default();
            let piping = info.piping && !pipe_ended;

            let client = Self {
                pane_id,
                endpoint: endpoint.clone(),
                stream: Arc::clone(&stream),
                tx: Some(tx),
                writer: Some(writer),
                pid: info.pid,
                tty: info.tty,
                bundled_conpty: info.bundled_conpty,
                piping,
                consumed_seq,
                last_modes,
            };

            Ok(AdoptedHolder {
                client,
                ring_oldest: oldest,
                ring_next: next,
                modes: info.modes,
                piping,
                spawn_id: info.spawn_id,
                needs_fresh_emulator,
            })
        })();

        if result.is_err() {
            // Do not send Close: a transient adoption error must not kill a
            // live pane program.
            let _ = hang_up(&stream);
        }
        result
    }

    /// Spawn a detached `tmxr __holder` for `pane_id`, authenticate, spawn
    /// `req` inside it, and start streaming its output into `output` / `events`.
    pub fn spawn_new(
        server_endpoint: &Endpoint,
        pane_id: PaneId,
        token: [u8; 16],
        orphan_timeout_ms: Option<u64>,
        req: SpawnRequest,
        output: Arc<OutputQueue>,
        events: Sender<Event>,
    ) -> Result<Self, String> {
        let holder_endpoint = Endpoint::holder(server_endpoint, pane_id)
            .map_err(|e| format!("could not build holder endpoint: {e}"))?;
        let exe = resolve_holder_exe()?;
        let args: Vec<OsString> = vec![HOLDER_ARG.into(), holder_endpoint.path().into()];
        let mut child =
            spawn_detached(&exe, &args).map_err(|e| format!("could not start pane holder: {e}"))?;

        let stream = match connect_with_retry(&holder_endpoint, &mut child) {
            Ok(stream) => stream,
            Err(e) => {
                child.terminate();
                let _ = holder_endpoint.release();
                return Err(e);
            }
        };

        match Self::handshake_and_spawn(
            pane_id,
            holder_endpoint.clone(),
            stream,
            token,
            orphan_timeout_ms,
            req,
            output,
            events,
        ) {
            Ok(mut client) => {
                reap_in_background(pane_id, child);
                client.last_modes = ModesRecord::default();
                Ok(client)
            }
            Err(e) => {
                child.terminate();
                let _ = holder_endpoint.release();
                Err(e)
            }
        }
    }

    /// Respawn a new program inside this same holder process (`respawn-pane`).
    ///
    /// Connects a fresh stream to the existing holder endpoint, authenticates
    /// with the same token, sends `ToHolder::Spawn`, starts streaming from the
    /// new program's initial sequence number, and hangs up the previous
    /// connection so its reader/writer threads exit cleanly.
    pub fn respawn(
        &mut self,
        token: [u8; 16],
        orphan_timeout_ms: Option<u64>,
        req: SpawnRequest,
        output: Arc<OutputQueue>,
        events: Sender<Event>,
    ) -> Result<(), String> {
        let stream = connect_existing(&self.endpoint)?;
        let replacement = Self::handshake_and_spawn(
            self.pane_id,
            self.endpoint.clone(),
            stream,
            token,
            orphan_timeout_ms,
            req,
            output,
            events,
        )?;
        let mut old = std::mem::replace(self, replacement);
        // Abort the old writer queue and hang up the old stream so both the
        // server-side and holder-side reader threads observe EOF and exit.
        if let Some(tx) = old.tx.take() {
            tx.abort();
        }
        let _ = hang_up(&old.stream);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn handshake_and_spawn(
        pane_id: PaneId,
        endpoint: Endpoint,
        stream: Stream,
        token: [u8; 16],
        orphan_timeout_ms: Option<u64>,
        req: SpawnRequest,
        output: Arc<OutputQueue>,
        events: Sender<Event>,
    ) -> Result<Self, String> {
        verify_peer_is_owner(&stream)
            .map_err(|e| format!("holder peer verification failed: {e}"))?;

        let stream = Arc::new(stream);
        let spawn_id = req.spawn_id;
        let hello = ToHolder::Hello {
            version: HOLDER_PROTOCOL_VERSION,
            caps: HolderCaps::NONE,
            token,
            orphan_timeout_ms,
        };
        write_holder_msg(&mut &*stream, &hello)
            .map_err(|e| format!("holder Hello write failed: {e}"))?;
        let _initial_hello = read_hello_or_error(&mut &*stream, "initial Hello")?;

        // Once Hello succeeded, the holder has promoted this connection to
        // `newest`: if any subsequent step fails, send a best-effort Close on
        // this stream so the holder is not left orphaned.
        let post_hello = (|| -> Result<Self, String> {
            write_holder_msg(&mut &*stream, &ToHolder::Spawn(req))
                .map_err(|e| format!("holder Spawn write failed: {e}"))?;
            let after_spawn = read_hello_or_error(&mut &*stream, "Spawn")?;

            let start_seq = after_spawn.ring_next;
            write_holder_msg(&mut &*stream, &ToHolder::TakeFrom { seq: start_seq })
                .map_err(|e| format!("holder TakeFrom write failed: {e}"))?;
            let (oldest, _next, pipe_ended) = read_take_from_reply(&mut &*stream)?;

            // Everything produced after our synchronous Spawn is live output.
            let live_from = start_seq;
            let consumed_seq = oldest.max(live_from);
            let (tx, writer) = start_io_threads(
                pane_id,
                spawn_id,
                Arc::clone(&stream),
                live_from,
                output,
                events,
            )?;

            Ok(Self {
                pane_id,
                endpoint,
                stream: Arc::clone(&stream),
                tx: Some(tx),
                writer: Some(writer),
                pid: after_spawn.pid,
                tty: after_spawn.tty,
                bundled_conpty: after_spawn.bundled_conpty,
                piping: after_spawn.piping && !pipe_ended,
                consumed_seq,
                last_modes: ModesRecord::default(),
            })
        })();

        if post_hello.is_err() {
            let _ = write_holder_msg(&mut &*stream, &ToHolder::Close);
            let _ = hang_up(&stream);
        }
        post_hello
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub const fn consumed_seq(&self) -> u64 {
        self.consumed_seq
    }

    /// Notify the holder that the server is exiting for an upgrade/restart and
    /// must retain everything from `snapshot_seq` without an orphan timeout.
    pub fn going(&self, snapshot_seq: u64) -> io::Result<()> {
        self.send(ToHolder::Going { snapshot_seq })
    }

    /// Disconnect from the holder without closing it so the pane program keeps
    /// running for a future server to adopt.
    pub fn detach(&mut self) {
        if let Some(tx) = self.tx.take() {
            tx.abort();
        }
        let _ = hang_up(&self.stream);
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn tty_name(&self) -> Option<&str> {
        self.tty.as_deref()
    }

    pub const fn bundled_conpty(&self) -> bool {
        self.bundled_conpty
    }

    /// Whether the holder reported an active `pipe-pane` child during the
    /// initial handshake (`FromHolder::Hello.piping`). Live pipe state is
    /// tracked on `Pane::holder_piping`.
    pub const fn initial_piping(&self) -> bool {
        self.piping
    }

    pub fn start_pipe(&self, req: PipeRequest) -> io::Result<()> {
        self.send(ToHolder::Pipe(req))
    }

    pub fn stop_pipe(&self) -> io::Result<()> {
        self.send(ToHolder::Unpipe)
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.send(ToHolder::Input(bytes.to_vec()))
    }

    pub fn resize(
        &self,
        rows: u16,
        cols: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> io::Result<()> {
        self.send(ToHolder::Resize {
            cols,
            rows,
            pixel_width,
            pixel_height,
        })
    }

    pub fn signal(&self, sig: HolderSignal) -> io::Result<()> {
        self.send(ToHolder::Signal(sig))
    }

    /// Ask the holder to terminate its program and exit, reliably enqueueing
    /// `ToHolder::Close` and waiting up to [`CLOSE_FLUSH_LIMIT`] for the writer
    /// thread to flush it before returning.
    pub fn close(&mut self) -> io::Result<()> {
        self.flush_final_and_detach(ToHolder::Close, "timed out queueing Close to holder")
    }

    /// Notify the holder that the server is exiting for an upgrade, reliably
    /// enqueueing `ToHolder::Going { snapshot_seq }` and waiting up to
    /// [`CLOSE_FLUSH_LIMIT`] for the writer thread to flush it and hang up
    /// without closing the holder.
    pub fn going_and_detach(&mut self, snapshot_seq: u64) -> io::Result<()> {
        self.flush_final_and_detach(
            ToHolder::Going { snapshot_seq },
            "timed out queueing Going to holder",
        )
    }

    fn flush_final_and_detach(
        &mut self,
        final_msg: ToHolder,
        timeout_msg: &'static str,
    ) -> io::Result<()> {
        let deadline = Instant::now() + CLOSE_FLUSH_LIMIT;
        let tx = self.tx.take();
        let res = if let Some(tx) = &tx {
            tx.push_final_and_close(final_msg, deadline, timeout_msg)
        } else {
            Ok(())
        };

        if let Some(handle) = self.writer.take() {
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                if let Some(tx) = &tx {
                    tx.abort();
                }
                let _ = hang_up(&self.stream);
            }
        }
        res
    }

    pub fn note_consumed_to(&mut self, end_seq: u64) {
        if end_seq > self.consumed_seq {
            self.consumed_seq = end_seq;
            let _ = self.send(ToHolder::Ack {
                seq: self.consumed_seq,
            });
        }
    }

    pub fn note_live_consumed(&mut self, len: u64, emu: &Emulator) {
        self.consumed_seq = self.consumed_seq.saturating_add(len);
        let _ = self.send(ToHolder::Ack {
            seq: self.consumed_seq,
        });
        let record = modes_record(emu);
        if record != self.last_modes {
            self.last_modes = record.clone();
            let _ = self.send(ToHolder::Modes {
                seq: self.consumed_seq,
                record,
            });
        }
    }

    fn send(&self, msg: ToHolder) -> io::Result<()> {
        let Some(tx) = &self.tx else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "holder connection closed",
            ));
        };
        tx.try_push(msg)
    }
}

/// Snapshot the input-affecting modes from `emu` for [`ToHolder::Modes`].
pub fn modes_record(emu: &Emulator) -> ModesRecord {
    let s = emu.screen();
    let (main, alt) = emu.kitty_flag_stacks();
    ModesRecord {
        bracketed_paste: s.bracketed_paste(),
        app_cursor: s.application_cursor(),
        app_keypad: s.application_keypad(),
        focus_events: emu.focus_reports(),
        mouse_mode: match s.mouse_protocol_mode() {
            vt1k::MouseProtocolMode::None => 0,
            vt1k::MouseProtocolMode::Press => 1,
            vt1k::MouseProtocolMode::PressRelease => 2,
            vt1k::MouseProtocolMode::ButtonMotion => 3,
            vt1k::MouseProtocolMode::AnyMotion => 4,
        },
        mouse_encoding: match s.mouse_protocol_encoding() {
            vt1k::MouseProtocolEncoding::Default => 0,
            vt1k::MouseProtocolEncoding::Utf8 => 1,
            vt1k::MouseProtocolEncoding::Sgr => 2,
        },
        alternate_screen: s.alternate_screen(),
        modify_other_keys: emu.input_modes().modify_other_keys,
        kitty_flags_main: main.to_vec(),
        kitty_flags_alt: alt.to_vec(),
    }
}

/// Apply a saved [`ModesRecord`] to a freshly created [`Emulator`] (for
/// post-crash / gap replay when no emulator snapshot is available), then
/// restore the pane's configured `alternate_screen`, `extended_keys`, and
/// `kitty_keys` policies.
pub fn apply_modes_record(
    emu: &mut Emulator,
    record: &ModesRecord,
    alternate_screen: bool,
    extended_keys: tmxr_term::ExtendedKeys,
    kitty_keys: bool,
) {
    use std::fmt::Write as _;
    let mut seq = String::new();
    let set_dec = |out: &mut String, mode: u16, on: bool| {
        let ch = if on { 'h' } else { 'l' };
        let _ = write!(out, "\x1b[?{mode}{ch}");
    };
    set_dec(&mut seq, 2004, record.bracketed_paste);
    set_dec(&mut seq, 1, record.app_cursor);
    seq.push_str(if record.app_keypad { "\x1b=" } else { "\x1b>" });
    set_dec(&mut seq, 1004, record.focus_events);
    match record.mouse_mode {
        1 => set_dec(&mut seq, 9, true),
        2 => set_dec(&mut seq, 1000, true),
        3 => set_dec(&mut seq, 1002, true),
        4 => set_dec(&mut seq, 1003, true),
        _ => {}
    }
    match record.mouse_encoding {
        1 => set_dec(&mut seq, 1005, true),
        2 => set_dec(&mut seq, 1006, true),
        _ => {}
    }
    if record.modify_other_keys > 0 && record.modify_other_keys <= 2 {
        let _ = write!(seq, "\x1b[>4;{}m", record.modify_other_keys);
    }
    for &flags in record.kitty_flags_main.iter().take(16) {
        let _ = write!(seq, "\x1b[>{flags}u");
    }
    if record.alternate_screen || !record.kitty_flags_alt.is_empty() {
        set_dec(&mut seq, 1049, true);
        for &flags in record.kitty_flags_alt.iter().take(16) {
            let _ = write!(seq, "\x1b[>{flags}u");
        }
        if !record.alternate_screen {
            set_dec(&mut seq, 1049, false);
        }
    }
    emu.set_alternate_screen(true);
    emu.set_extended_keys(tmxr_term::ExtendedKeys::On);
    emu.set_kitty_keys(true);
    drop(emu.process(seq.as_bytes()));
    drop(emu.take_queries());
    let _ = emu.take_bell();
    drop(emu.take_clipboard());
    drop(emu.take_passthrough());
    drop(emu.take_rename());
    drop(emu.take_shell_marks());
    emu.set_alternate_screen(alternate_screen);
    emu.set_extended_keys(extended_keys);
    emu.set_kitty_keys(kitty_keys);
}

/// Process replayed holder output into `emu` without leaving any side effects
/// queued: query replies, pending queries, bells, clipboard writes,
/// passthrough payloads, window renames, and shell marks are all discarded.
///
/// When `allow_title` is `false`, any title change caused by `bytes` is
/// reverted. Returns `true` if the pane title changed and `allow_title` is
/// `true`.
pub fn replay_into_emulator(emu: &mut Emulator, bytes: &[u8], allow_title: bool) -> bool {
    let title = emu.title().map(str::to_owned);
    drop(emu.process(bytes));
    drop(emu.take_queries());
    let _ = emu.take_bell();
    drop(emu.take_clipboard());
    drop(emu.take_passthrough());
    drop(emu.take_rename());
    drop(emu.take_shell_marks());
    let retitled = allow_title && emu.title() != title.as_deref();
    if !allow_title && emu.title() != title.as_deref() {
        match title {
            Some(t) => emu.set_title(t),
            None => emu.clear_title(),
        }
    }
    retitled
}

struct HelloInfo {
    pid: Option<u32>,
    tty: Option<String>,
    bundled_conpty: bool,
    spawn_id: u64,
    ring_oldest: u64,
    ring_next: u64,
    modes: Option<(u64, ModesRecord)>,
    piping: bool,
}

fn read_hello_or_error<R: io::Read>(stream: &mut R, stage: &str) -> Result<HelloInfo, String> {
    loop {
        match read_holder_msg::<_, FromHolder>(stream) {
            Ok(Some(FromHolder::Hello {
                bundled_conpty,
                pid,
                tty,
                spawn_id,
                ring_oldest,
                ring_next,
                modes,
                piping,
                ..
            })) => {
                return Ok(HelloInfo {
                    pid,
                    tty,
                    bundled_conpty,
                    spawn_id,
                    ring_oldest,
                    ring_next,
                    modes,
                    piping,
                });
            }
            Ok(Some(FromHolder::Error(msg))) => return Err(msg),
            Ok(Some(FromHolder::PipeEnded)) => {}
            Ok(Some(other)) => {
                return Err(format!(
                    "unexpected holder message during {stage}: {other:?}"
                ));
            }
            Ok(None) => return Err(format!("holder closed connection during {stage}")),
            Err(e) => return Err(format!("holder read failed during {stage}: {e}")),
        }
    }
}

fn read_take_from_reply<R: io::Read>(stream: &mut R) -> Result<(u64, u64, bool), String> {
    let mut pipe_ended = false;
    loop {
        match read_holder_msg::<_, FromHolder>(stream) {
            Ok(Some(FromHolder::TakeFromReply { oldest, next })) => {
                return Ok((oldest, next, pipe_ended));
            }
            Ok(Some(FromHolder::Error(msg))) => return Err(msg),
            Ok(Some(FromHolder::PipeEnded)) => {
                pipe_ended = true;
            }
            Ok(Some(other)) => {
                return Err(format!(
                    "unexpected holder message after TakeFrom: {other:?}"
                ));
            }
            Ok(None) => return Err("holder closed connection after TakeFrom".into()),
            Err(e) => return Err(format!("holder read failed after TakeFrom: {e}")),
        }
    }
}

fn start_io_threads(
    pane_id: PaneId,
    spawn_id: u64,
    stream: Arc<Stream>,
    live_from: u64,
    output: Arc<OutputQueue>,
    events: Sender<Event>,
) -> Result<(ToHolderQueue, JoinHandle<()>), String> {
    let tx = ToHolderQueue::new();

    let writer_queue = tx.clone();
    let write_stream = Arc::clone(&stream);
    let writer = std::thread::Builder::new()
        .name(format!("tmxr-hwrite-{pane_id}"))
        .spawn(move || {
            while let Some(msg) = writer_queue.pop() {
                if write_holder_msg(&mut &*write_stream, &msg).is_err() {
                    break;
                }
            }
            // Mark the queue closed/aborted so any future sends fail with
            // BrokenPipe rather than piling up after the writer has exited.
            writer_queue.abort();
            // Hang up once nothing more will be written so the reader thread
            // wakes and exits rather than holding the stream open.
            let _ = hang_up(&write_stream);
        })
        .map_err(|e| format!("could not start holder writer thread: {e}"))?;

    let read_stream = Arc::clone(&stream);
    if let Err(e) = std::thread::Builder::new()
        .name(format!("tmxr-hread-{pane_id}"))
        .spawn(move || {
            loop {
                match read_holder_msg::<_, FromHolder>(&mut &*read_stream) {
                    Ok(Some(FromHolder::Output { seq, bytes })) => {
                        if bytes.is_empty() {
                            continue;
                        }
                        let end = seq.saturating_add(bytes.len() as u64);
                        if end <= live_from {
                            if events
                                .send(Event::HolderReplay {
                                    pane: pane_id,
                                    spawn: spawn_id,
                                    bytes,
                                    end_seq: end,
                                })
                                .is_err()
                            {
                                return;
                            }
                        } else if seq < live_from {
                            let split = usize::try_from(live_from - seq).unwrap_or(bytes.len());
                            let replay = bytes[..split].to_vec();
                            let live = &bytes[split..];
                            if events
                                .send(Event::HolderReplay {
                                    pane: pane_id,
                                    spawn: spawn_id,
                                    bytes: replay,
                                    end_seq: live_from,
                                })
                                .is_err()
                            {
                                return;
                            }
                            if !live.is_empty()
                                && output.push(live)
                                && events.send(Event::PtyOutput(pane_id, spawn_id)).is_err()
                            {
                                return;
                            }
                        } else if output.push(&bytes)
                            && events.send(Event::PtyOutput(pane_id, spawn_id)).is_err()
                        {
                            return;
                        }
                    }
                    Ok(Some(FromHolder::Eof)) => {
                        if events
                            .send(Event::Pty(pane_id, spawn_id, PtyEvent::Eof))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Ok(Some(FromHolder::Exited { code, signal })) => {
                        if events
                            .send(Event::Pty(
                                pane_id,
                                spawn_id,
                                PtyEvent::Exited { code, signal },
                            ))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Ok(Some(FromHolder::PipeEnded)) => {
                        if events
                            .send(Event::HolderPipeEnded {
                                pane: pane_id,
                                spawn: spawn_id,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Ok(Some(FromHolder::Error(msg))) => {
                        tracing::warn!(pane = pane_id, "holder error: {msg}");
                    }
                    Ok(Some(FromHolder::Hello { .. } | FromHolder::TakeFromReply { .. })) => {}
                    Ok(None) => break,
                    Err(e) => {
                        tracing::debug!(pane = pane_id, "holder reader ended: {e}");
                        break;
                    }
                }
            }
        })
    {
        tx.abort();
        let _ = writer.join();
        return Err(format!("could not start holder reader thread: {e}"));
    }

    Ok((tx, writer))
}

/// Wake any thread blocked reading `stream` and close both directions on Unix.
#[cfg(unix)]
fn hang_up(stream: &Stream) -> io::Result<()> {
    use std::os::fd::{
        AsFd as _,
        AsRawFd as _,
    };
    let Stream::UdSocket(socket) = stream;
    // SAFETY: shutdown takes no pointers and names the socket `stream` keeps
    // open for the call.
    if unsafe { libc::shutdown(socket.as_fd().as_raw_fd(), libc::SHUT_RDWR) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Cancel pending synchronous I/O on the client end of a Windows named pipe so
/// the reader thread wakes and exits.
#[cfg(windows)]
fn hang_up(stream: &Stream) -> io::Result<()> {
    use std::os::windows::io::{
        AsHandle as _,
        AsRawHandle as _,
    };
    use windows_sys::Win32::System::IO::CancelIoEx;
    let Stream::NamedPipe(pipe) = stream;
    // SAFETY: `pipe` keeps the handle open for the call; null overlapped cancels
    // all pending I/O on the handle.
    if unsafe { CancelIoEx(pipe.as_handle().as_raw_handle(), std::ptr::null()) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn connect_existing(endpoint: &Endpoint) -> Result<Stream, String> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        match endpoint.connect() {
            Ok(stream) => return Ok(stream),
            Err(e) if Instant::now() >= deadline => {
                return Err(format!("could not reconnect to pane holder: {e}"));
            }
            Err(_) => std::thread::sleep(CONNECT_RETRY),
        }
    }
}

fn connect_with_retry(endpoint: &Endpoint, child: &mut DetachedChild) -> Result<Stream, String> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        match endpoint.connect() {
            Ok(stream) => return Ok(stream),
            Err(e) => {
                if let Some(status) = child.try_exited() {
                    return Err(format!("pane holder exited before listening ({status})"));
                }
                if Instant::now() >= deadline {
                    return Err(format!("timed out waiting for pane holder: {e}"));
                }
                std::thread::sleep(CONNECT_RETRY);
            }
        }
    }
}

#[cfg(unix)]
struct DetachedChild(std::process::Child);

#[cfg(unix)]
impl DetachedChild {
    fn try_exited(&mut self) -> Option<String> {
        self.0.try_wait().ok().flatten().map(|s| s.to_string())
    }

    fn terminate(mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
fn reap_in_background(pane_id: PaneId, mut child: DetachedChild) {
    let _ = std::thread::Builder::new()
        .name(format!("tmxr-hreap-{pane_id}"))
        .spawn(move || {
            let _ = child.0.wait();
        });
}

#[cfg(unix)]
fn spawn_detached(exe: &Path, args: &[OsString]) -> io::Result<DetachedChild> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut cmd = tmxr_term::child::command(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and touches no memory, which is all
    // a pre_exec hook may do between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn().map(DetachedChild)
}

#[cfg(windows)]
struct DetachedChild(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl DetachedChild {
    fn try_exited(&mut self) -> Option<String> {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess,
            WaitForSingleObject,
        };
        // SAFETY: self.0 is a live process handle.
        let waited = unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) };
        if waited != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0u32;
        // SAFETY: self.0 is a live process handle and code is a live u32.
        let ok = unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &raw mut code) };
        Some(if ok != 0 {
            format!("exit code {code}")
        } else {
            "exited".into()
        })
    }

    fn terminate(self) {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::System::Threading::TerminateProcess;
        // SAFETY: self.0 is a live process handle owned by us.
        unsafe {
            TerminateProcess(self.0.as_raw_handle(), 1);
        }
    }
}

#[cfg(windows)]
fn reap_in_background(_pane_id: PaneId, child: DetachedChild) {
    // Windows has no zombie processes; closing the process handle lets the
    // holder outlive the server cleanly.
    drop(child);
}

#[cfg(windows)]
fn spawn_detached(exe: &Path, args: &[OsString]) -> io::Result<DetachedChild> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{
        FromRawHandle as _,
        OwnedHandle,
    };
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP,
        CreateProcessW,
        DETACHED_PROCESS,
        PROCESS_INFORMATION,
        STARTF_USESTDHANDLES,
        STARTUPINFOW,
    };
    let program: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut line = Vec::new();
    line.push(u16::from(b'"'));
    line.extend(exe.as_os_str().encode_wide());
    line.push(u16::from(b'"'));
    for a in args {
        line.push(u16::from(b' '));
        quote_arg(&a.encode_wide().collect::<Vec<_>>(), &mut line);
    }
    line.push(0);
    // SAFETY: STARTUPINFOW is integers, pointers and handles; all-zero is valid.
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESTDHANDLES;
    // SAFETY: as above.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `program` and `line` are NUL-terminated and live through the
    // call; `si` and `pi` are valid structs of the sizes CreateProcessW expects.
    let ok = unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: hThread and hProcess were created by CreateProcessW; we close
    // hThread immediately and wrap hProcess in an OwnedHandle.
    let process = unsafe {
        CloseHandle(pi.hThread);
        OwnedHandle::from_raw_handle(pi.hProcess)
    };
    Ok(DetachedChild(process))
}

#[cfg(windows)]
fn quote_arg(arg: &[u16], out: &mut Vec<u16>) {
    let (quote, backslash) = (u16::from(b'"'), u16::from(b'\\'));
    let plain = !arg.is_empty()
        && !arg
            .iter()
            .any(|&c| c == quote || c == u16::from(b' ') || c == u16::from(b'\t'));
    if plain {
        out.extend_from_slice(arg);
        return;
    }
    out.push(quote);
    let mut backslashes = 0;
    for &c in arg {
        if c == backslash {
            backslashes += 1;
        } else {
            if c == quote {
                out.extend(std::iter::repeat_n(backslash, backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n(backslash, backslashes));
    out.push(quote);
}

/// Sibling binaries shipped alongside `tmxr.exe` on Windows for bundled ConPTY.
const CONPTY_SIBLINGS: &[&str] = &["conpty.dll", "OpenConsole.exe"];

/// Stage `src_exe` (and any sibling `conpty.dll` / `OpenConsole.exe` next to
/// it) into `<cache_root>/<version>/` and best-effort sweep other version
/// directories under `cache_root`.
///
/// On Windows, running pane holders lock the executable and ConPTY DLLs they
/// were started from; spawning holders from a per-version cache copy keeps
/// package upgrades (`scoop update`, etc.) unblocked.
pub fn stage_holder_binary(
    src_exe: &Path,
    cache_root: &Path,
    version: &str,
) -> io::Result<PathBuf> {
    use std::path::Component;
    if version.contains(['/', '\\']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid holder cache version",
        ));
    }
    let mut comps = Path::new(version).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(normal)), None) if normal == std::ffi::OsStr::new(version) => {}
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid holder cache version",
            ));
        }
    }
    let exe_name = src_exe.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "holder executable has no file name",
        )
    })?;
    let version_dir = cache_root.join(version);
    std::fs::create_dir_all(&version_dir)?;

    let staged_exe = version_dir.join(exe_name);
    stage_file(src_exe, &staged_exe)?;

    if let Some(src_dir) = src_exe.parent() {
        for sibling in CONPTY_SIBLINGS {
            let sibling_src = src_dir.join(sibling);
            if sibling_src.is_file() {
                stage_file(&sibling_src, &version_dir.join(sibling))?;
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(cache_root) {
        for entry in entries.flatten() {
            if entry.file_name() == std::ffi::OsStr::new(version) {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                // Best-effort: silently ignore directories still locked by an
                // older running holder on Windows.
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    Ok(staged_exe)
}

fn stage_file(src: &Path, dst: &Path) -> io::Result<()> {
    use std::sync::atomic::{
        AtomicU64,
        Ordering,
    };
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let src_meta = std::fs::metadata(src)?;
    let src_mtime = src_meta.modified().ok();
    if let Ok(dst_meta) = std::fs::metadata(dst)
        && dst_meta.len() == src_meta.len()
        && dst_meta.modified().ok() == src_mtime
    {
        return Ok(());
    }

    let parent = dst.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "staged file has no parent directory",
        )
    })?;
    let name = dst
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));

    if let Err(e) = std::fs::copy(src, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Some(mtime) = src_mtime
        && let Ok(file) = std::fs::OpenOptions::new().write(true).open(&tmp)
    {
        let _ = file.set_modified(mtime);
    }

    match std::fs::rename(&tmp, dst) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            // On Windows, replacing a staged binary currently locked by a
            // running holder of the same version (or racing another spawn)
            // fails with sharing/access error; reuse the existing staged copy.
            if dst.is_file() { Ok(()) } else { Err(e) }
        }
    }
}

#[cfg(windows)]
fn resolve_holder_exe() -> Result<PathBuf, String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("could not locate tmxr executable: {e}"))?;
    if let Ok(cache_root) = hjkl_xdg::cache_dir("tmxr").map(|d| d.join("holders")) {
        match stage_holder_binary(&exe, &cache_root, env!("CARGO_PKG_VERSION")) {
            Ok(staged) => return Ok(staged),
            Err(e) => {
                tracing::warn!(
                    "could not stage pane holder binary: {e}; falling back to current_exe"
                );
            }
        }
    }
    Ok(exe)
}

#[cfg(unix)]
fn resolve_holder_exe() -> Result<PathBuf, String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("could not locate tmxr executable: {e}"))?;
    Ok(resolve_unix_holder_exe(
        exe,
        std::env::var_os("PATH").as_deref(),
    ))
}

#[cfg(unix)]
fn resolve_unix_holder_exe(current_exe: PathBuf, path_env: Option<&std::ffi::OsStr>) -> PathBuf {
    let stripped = strip_deleted_suffix(&current_exe);
    if stripped.is_none() && is_executable_file(&current_exe) {
        return current_exe;
    }
    if let Some(installed) = stripped
        && is_executable_file(&installed)
    {
        return installed;
    }
    if let Some(found) = find_on_path("tmxr", path_env) {
        return found;
    }
    #[cfg(target_os = "linux")]
    {
        let proc_self = Path::new("/proc/self/exe");
        if proc_self.exists() {
            return proc_self.to_path_buf();
        }
    }
    current_exe
}

#[cfg(unix)]
fn strip_deleted_suffix(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::{
        OsStrExt as _,
        OsStringExt as _,
    };
    let stripped = path.as_os_str().as_bytes().strip_suffix(b" (deleted)")?;
    Some(PathBuf::from(OsString::from_vec(stripped.to_vec())))
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
}

#[cfg(unix)]
fn find_on_path(name: &str, path_env: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Pane,
        Session,
        Window,
    };

    #[test]
    fn holder_modes_record_reflects_emulator_state() {
        let mut emu = Emulator::new(24, 80, 100);
        emu.set_kitty_keys(true);
        let initial = modes_record(&emu);
        assert!(!initial.bracketed_paste);
        assert!(!initial.app_cursor);
        assert!(!initial.focus_events);
        assert!(!initial.alternate_screen);
        assert_eq!(initial.mouse_mode, 0);
        assert!(initial.kitty_flags_main.is_empty());

        // Enable bracketed paste (?2004h), app cursor (?1h), focus (?1004h),
        // button-motion mouse (?1002h) + SGR (?1006h), kitty flags (>5u), and
        // alternate screen (?1049h) with its own kitty flags (>1u).
        emu.process(
            b"\x1b[?2004h\x1b[?1h\x1b[?1004h\x1b[?1002h\x1b[?1006h\x1b[>5u\x1b[?1049h\x1b[>1u",
        );
        let after = modes_record(&emu);
        assert!(after.bracketed_paste);
        assert!(after.app_cursor);
        assert!(after.focus_events);
        assert_eq!(after.mouse_mode, 3);
        assert_eq!(after.mouse_encoding, 2);
        assert!(after.alternate_screen);
        assert_eq!(after.kitty_flags_main, vec![5]);
        assert_eq!(after.kitty_flags_alt, vec![1]);
    }

    #[test]
    fn holder_replay_mode_discards_side_effects() {
        let (mut srv, _rx) = crate::server::testing::with_client(None);
        srv.cfg.window.allow_rename = true;
        srv.cfg.window.monitor_bell = true;
        srv.cfg.window.monitor_activity = true;
        srv.cfg.set_clipboard = "on".into();

        // Install a minimal session, window, and empty pane (no real PTY).
        let sid = 0;
        let wid = 0;
        let pid = 0;
        let mut windows = std::collections::BTreeMap::new();
        windows.insert(0, wid);
        srv.sessions.insert(
            sid,
            Session {
                id: sid,
                name: "s".into(),
                windows,
                current: 0,
                stack: Vec::new(),
                cwd: PathBuf::from("/"),
                env: crate::model::Environment::default(),
                hooks: crate::hooks::HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
                options: tmxr_config::OwnSessionOptions::default(),
                created: std::time::SystemTime::now(),
                last_used: Instant::now(),
                activity: std::time::SystemTime::now(),
                last_attached: None,
                key_at: None,
                pasting: false,
                seen: Instant::now(),
            },
        );
        srv.windows.insert(
            wid,
            Window {
                id: wid,
                name: "orig".into(),
                layout: hjkl_layout::LayoutTree::Leaf(pid as usize),
                order: Vec::new(),
                active: pid,
                last_panes: Vec::new(),
                latest: None,
                zoomed: false,
                bell: std::collections::BTreeSet::new(),
                cols: 80,
                rows: 24,
                xpixel: 0,
                ypixel: 0,
                preset: 0,
                old_layout: None,
                options: tmxr_config::OwnOptions::default(),
                activity: std::collections::BTreeSet::new(),
                silence: std::collections::BTreeSet::new(),
                silence_raised: false,
                last_output: Instant::now(),
                hooks: crate::hooks::HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
            },
        );
        srv.panes.insert(
            pid,
            Pane {
                id: pid,
                window: wid,
                pty: PaneIo::empty(),
                emu: Emulator::new(24, 80, 100),
                rect: hjkl_layout::LayoutRect::new(0, 0, 80, 24),
                start_cwd: PathBuf::from("/"),
                copy: None,
                saved_copy: None,
                last_search: None,
                spawn: 0,
                argv: Vec::new(),
                dead: None,
                dead_time: None,
                dead_signal: None,
                dead_line_at: None,
                clock: false,
                view: None,
                input_off: false,
                focused: false,
                output: crate::output::OutputHandle::default(),
                pipe: None,
                holder_piping: false,
                hooks: crate::hooks::HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
                options: tmxr_config::OwnOptions::default(),
                scrollbar_shown_until: None,
            },
        );

        // Replay bytes containing DA1 query, OSC 10 colour query, BEL, OSC 52
        // clipboard write ("hi"), ESC k window rename, OSC 133 prompt mark, and
        // visible screen text.
        let replay =
            b"replayed-ok\x1b[c\x1b]10;?\x07\x07\x1b]52;c;aGk=\x07\x1bknewname\x1b\\\x1b]133;A\x07";
        srv.replay_pane_output(pid, replay);

        let pane = srv.panes.get_mut(&pid).unwrap();
        let screen_text = pane.emu.screen().contents();
        assert!(
            screen_text.contains("replayed-ok"),
            "replayed text should appear on screen: {screen_text:?}"
        );
        // No side effects left queued in the emulator.
        assert!(pane.emu.take_queries().is_empty());
        assert!(!pane.emu.take_bell());
        assert!(pane.emu.take_clipboard().is_empty());
        assert!(pane.emu.take_passthrough().is_empty());
        assert!(pane.emu.take_rename().is_none());
        assert!(pane.emu.take_shell_marks().is_empty());

        // No server-side side effects were triggered.
        assert!(srv.pending_hooks.is_empty(), "replay must not fire hooks");
        assert!(srv.buffers.is_empty(), "replay must not write clipboard");
        assert_eq!(
            srv.windows[&wid].name, "orig",
            "replay must not rename the window"
        );
        assert!(
            srv.windows[&wid].bell.is_empty(),
            "replay must not raise bell alerts"
        );
        assert!(
            srv.windows[&wid].activity.is_empty(),
            "replay must not raise activity alerts"
        );
    }

    #[test]
    fn apply_modes_record_round_trips() {
        let mut emu = Emulator::new(24, 80, 100);
        let want = ModesRecord {
            bracketed_paste: true,
            app_cursor: true,
            app_keypad: true,
            focus_events: true,
            mouse_mode: 3,
            mouse_encoding: 2,
            alternate_screen: true,
            modify_other_keys: 2,
            kitty_flags_main: vec![1, 5],
            kitty_flags_alt: vec![3],
        };
        apply_modes_record(&mut emu, &want, true, tmxr_term::ExtendedKeys::On, true);
        assert_eq!(modes_record(&emu), want);

        // When `kitty_keys` is disabled, kitty flag stacks are cleared.
        let mut emu_no_kitty = Emulator::new(24, 80, 100);
        apply_modes_record(
            &mut emu_no_kitty,
            &want,
            true,
            tmxr_term::ExtendedKeys::Off,
            false,
        );
        let got = modes_record(&emu_no_kitty);
        assert!(got.kitty_flags_main.is_empty());
        assert!(got.kitty_flags_alt.is_empty());
        assert!(got.bracketed_paste);
    }

    #[test]
    fn stage_holder_binary_copies_exe_and_conpty_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("install");
        let cache_root = dir.path().join("cache");
        std::fs::create_dir_all(&src_dir).unwrap();

        let src_exe = src_dir.join("tmxr.exe");
        std::fs::write(&src_exe, b"exe-bytes").unwrap();
        std::fs::write(src_dir.join("conpty.dll"), b"dll-bytes").unwrap();
        std::fs::write(src_dir.join("OpenConsole.exe"), b"console-bytes").unwrap();
        std::fs::write(src_dir.join("unrelated.txt"), b"ignored").unwrap();

        let staged = stage_holder_binary(&src_exe, &cache_root, "0.19.0").unwrap();
        let version_dir = cache_root.join("0.19.0");
        assert_eq!(staged, version_dir.join("tmxr.exe"));
        assert_eq!(std::fs::read(&staged).unwrap(), b"exe-bytes");
        assert_eq!(
            std::fs::read(version_dir.join("conpty.dll")).unwrap(),
            b"dll-bytes"
        );
        assert_eq!(
            std::fs::read(version_dir.join("OpenConsole.exe")).unwrap(),
            b"console-bytes"
        );
        assert!(!version_dir.join("unrelated.txt").exists());
    }

    #[test]
    fn stage_holder_binary_skips_redundant_copy_and_updates_on_change() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("install");
        let cache_root = dir.path().join("cache");
        std::fs::create_dir_all(&src_dir).unwrap();

        let src_exe = src_dir.join("tmxr.exe");
        std::fs::write(&src_exe, b"version-one").unwrap();

        let staged = stage_holder_binary(&src_exe, &cache_root, "0.19.0").unwrap();
        let meta_first = std::fs::metadata(&staged).unwrap();

        // Second call with unchanged source must skip copying (same inode/mtime).
        let staged_again = stage_holder_binary(&src_exe, &cache_root, "0.19.0").unwrap();
        assert_eq!(staged_again, staged);
        let meta_second = std::fs::metadata(&staged_again).unwrap();
        assert_eq!(
            meta_first.modified().unwrap(),
            meta_second.modified().unwrap()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            assert_eq!(meta_first.ino(), meta_second.ino());
        }

        // Updating source size causes a fresh atomic copy into the cache.
        std::fs::write(&src_exe, b"version-one-rebuilt").unwrap();
        let staged_updated = stage_holder_binary(&src_exe, &cache_root, "0.19.0").unwrap();
        assert_eq!(
            std::fs::read(&staged_updated).unwrap(),
            b"version-one-rebuilt"
        );
    }

    #[test]
    fn stage_holder_binary_prunes_old_version_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("install");
        let cache_root = dir.path().join("cache");
        std::fs::create_dir_all(&src_dir).unwrap();

        let old_dir = cache_root.join("0.18.0");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("tmxr.exe"), b"old").unwrap();

        let src_exe = src_dir.join("tmxr.exe");
        std::fs::write(&src_exe, b"new").unwrap();

        let staged = stage_holder_binary(&src_exe, &cache_root, "0.19.0").unwrap();
        assert!(staged.is_file());
        assert!(!old_dir.exists(), "old version directory should be pruned");
    }

    #[test]
    fn stage_holder_binary_rejects_invalid_versions() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("install");
        let cache_root = dir.path().join("cache");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src_exe = src_dir.join("tmxr.exe");
        std::fs::write(&src_exe, b"bin").unwrap();

        for bad in ["", "..", ".", "a/b", "a\\b", "0.19.0/", "0.19.0/."] {
            let err = stage_holder_binary(&src_exe, &cache_root, bad)
                .expect_err(&format!("expected version {bad:?} to be rejected"));
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_unix_holder_exe_handles_deleted_suffix() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();

        // 1. Deleted suffix with upgraded binary installed at the stripped path.
        let installed = bin_dir.join("tmxr");
        std::fs::write(&installed, b"new-bin").unwrap();
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let deleted = PathBuf::from(format!("{} (deleted)", installed.display()));
        assert_eq!(resolve_unix_holder_exe(deleted, None), installed);

        // 2. Deleted suffix whose stripped path is gone falls back to PATH.
        let gone_deleted = dir.path().join("old/tmxr (deleted)");
        assert_eq!(
            resolve_unix_holder_exe(gone_deleted, Some(bin_dir.as_os_str())),
            installed
        );
    }

    #[test]
    fn holder_piping_drives_pane_pipe_and_clears_on_holder_pipe_ended() {
        let (mut srv, _rx) = crate::server::testing::with_client(None);
        let (sid, wid, pid, spawn) = (0, 0, 0, 7);
        let mut windows = std::collections::BTreeMap::new();
        windows.insert(0, wid);
        srv.sessions.insert(
            sid,
            Session {
                id: sid,
                name: "s".into(),
                windows,
                current: 0,
                stack: Vec::new(),
                cwd: PathBuf::from("/"),
                env: crate::model::Environment::default(),
                hooks: crate::hooks::HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
                options: tmxr_config::OwnSessionOptions::default(),
                created: std::time::SystemTime::now(),
                last_used: Instant::now(),
                activity: std::time::SystemTime::now(),
                last_attached: None,
                key_at: None,
                pasting: false,
                seen: Instant::now(),
            },
        );
        srv.windows.insert(
            wid,
            Window {
                id: wid,
                name: "w".into(),
                layout: hjkl_layout::LayoutTree::Leaf(pid as usize),
                order: Vec::new(),
                active: pid,
                last_panes: Vec::new(),
                latest: None,
                zoomed: false,
                bell: std::collections::BTreeSet::new(),
                cols: 80,
                rows: 24,
                xpixel: 0,
                ypixel: 0,
                preset: 0,
                old_layout: None,
                options: tmxr_config::OwnOptions::default(),
                activity: std::collections::BTreeSet::new(),
                silence: std::collections::BTreeSet::new(),
                silence_raised: false,
                last_output: Instant::now(),
                hooks: crate::hooks::HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
            },
        );
        srv.panes.insert(
            pid,
            Pane {
                id: pid,
                window: wid,
                pty: PaneIo::empty(),
                emu: Emulator::new(24, 80, 100),
                rect: hjkl_layout::LayoutRect::new(0, 0, 80, 24),
                start_cwd: PathBuf::from("/"),
                copy: None,
                saved_copy: None,
                last_search: None,
                spawn,
                argv: Vec::new(),
                dead: None,
                dead_time: None,
                dead_signal: None,
                dead_line_at: None,
                clock: false,
                view: None,
                input_off: false,
                focused: false,
                output: crate::output::OutputHandle::default(),
                pipe: None,
                holder_piping: false,
                hooks: crate::hooks::HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
                options: tmxr_config::OwnOptions::default(),
                scrollbar_shown_until: None,
            },
        );

        let pane_pipe_var = |srv: &crate::server::Server| {
            let vars = crate::vars::Vars::for_pane(srv, Some(pid), None);
            tmxr_command::format::expand("#{pane_pipe}", &vars)
        };

        assert!(!srv.panes[&pid].is_piping());
        assert_eq!(pane_pipe_var(&srv), "0");

        srv.panes.get_mut(&pid).unwrap().holder_piping = true;
        assert!(srv.panes[&pid].is_piping());
        assert_eq!(pane_pipe_var(&srv), "1");

        // Stale spawn id must not clear the current pipe state.
        srv.handle_event(Event::HolderPipeEnded {
            pane: pid,
            spawn: spawn - 1,
        });
        assert!(srv.panes[&pid].is_piping());
        assert_eq!(pane_pipe_var(&srv), "1");

        // Matching spawn id clears holder_piping and #{pane_pipe}.
        srv.handle_event(Event::HolderPipeEnded { pane: pid, spawn });
        assert!(!srv.panes[&pid].is_piping());
        assert_eq!(pane_pipe_var(&srv), "0");
    }

    #[test]
    fn to_holder_queue_coalesces_input_ack_resize_and_enforces_bounds() {
        // 1. 3,000 1-byte Input messages coalesce into a single 3,000-byte frame.
        let q = ToHolderQueue::new();
        let mut expected = Vec::with_capacity(3_000);
        for i in 0..3_000usize {
            let b = (i % 251) as u8;
            expected.push(b);
            q.try_push(ToHolder::Input(vec![b])).unwrap();
        }
        q.close();
        assert_eq!(q.pop(), Some(ToHolder::Input(expected)));
        assert_eq!(q.pop(), None);

        // 2. Input does not coalesce across non-Input frames (preserves ordering),
        //    adjacent Ack frames coalesce to max seq, and adjacent Resize frames
        //    coalesce to the latest dimensions.
        let q = ToHolderQueue::new();
        q.try_push(ToHolder::Input(b"ab".to_vec())).unwrap();
        q.try_push(ToHolder::Input(b"cd".to_vec())).unwrap();
        q.try_push(ToHolder::Resize {
            cols: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
        q.try_push(ToHolder::Resize {
            cols: 120,
            rows: 40,
            pixel_width: 960,
            pixel_height: 640,
        })
        .unwrap();
        q.try_push(ToHolder::Input(b"ef".to_vec())).unwrap();
        q.try_push(ToHolder::Signal(HolderSignal::Hangup)).unwrap();
        q.try_push(ToHolder::Input(b"gh".to_vec())).unwrap();
        q.try_push(ToHolder::Ack { seq: 100 }).unwrap();
        q.try_push(ToHolder::Ack { seq: 50 }).unwrap();
        q.try_push(ToHolder::Ack { seq: 250 }).unwrap();
        q.close();

        assert_eq!(q.pop(), Some(ToHolder::Input(b"abcd".to_vec())));
        assert_eq!(
            q.pop(),
            Some(ToHolder::Resize {
                cols: 120,
                rows: 40,
                pixel_width: 960,
                pixel_height: 640,
            })
        );
        assert_eq!(q.pop(), Some(ToHolder::Input(b"ef".to_vec())));
        assert_eq!(q.pop(), Some(ToHolder::Signal(HolderSignal::Hangup)));
        assert_eq!(q.pop(), Some(ToHolder::Input(b"gh".to_vec())));
        assert_eq!(q.pop(), Some(ToHolder::Ack { seq: 250 }));
        assert_eq!(q.pop(), None);

        // 3. Input splits into a new frame when coalescing would exceed
        //    MAX_COALESCED_INPUT, and returns WouldBlock once HOLDER_WRITE_BYTES
        //    is exceeded (and recovers once frames are popped).
        let q = ToHolderQueue::new();
        let chunk_count = HOLDER_WRITE_BYTES / MAX_COALESCED_INPUT;
        for _ in 0..chunk_count {
            q.try_push(ToHolder::Input(vec![b'x'; MAX_COALESCED_INPUT]))
                .unwrap();
        }
        let err = q
            .try_push(ToHolder::Input(vec![b'y']))
            .expect_err("exceeding HOLDER_WRITE_BYTES must return WouldBlock");
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);

        // Pop one chunk and verify byte accounting allows pushing again.
        assert_eq!(
            q.pop(),
            Some(ToHolder::Input(vec![b'x'; MAX_COALESCED_INPUT]))
        );
        q.try_push(ToHolder::Input(vec![b'z'; MAX_COALESCED_INPUT]))
            .unwrap();
        q.abort();
        assert_eq!(q.pop(), None);

        // 4. Frame count bound (HOLDER_WRITE_QUEUE) still returns WouldBlock for
        //    non-coalescing frames.
        let q = ToHolderQueue::new();
        for _ in 0..HOLDER_WRITE_QUEUE {
            q.try_push(ToHolder::Signal(HolderSignal::Hangup)).unwrap();
        }
        let err = q
            .try_push(ToHolder::Signal(HolderSignal::Hangup))
            .expect_err("exceeding HOLDER_WRITE_QUEUE must return WouldBlock");
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn to_holder_queue_close_abort_and_push_final_lifecycle() {
        // 1. try_push returns BrokenPipe after close() and after abort().
        let q = ToHolderQueue::new();
        q.close();
        let err = q
            .try_push(ToHolder::Input(b"x".to_vec()))
            .expect_err("push after close must fail");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);

        let q = ToHolderQueue::new();
        q.abort();
        let err = q
            .try_push(ToHolder::Input(b"x".to_vec()))
            .expect_err("push after abort must fail");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);

        // 2. push_final_and_close waits when full, wakes when pop() frees a
        //    slot, appends the final message, and closes the queue.
        let q = ToHolderQueue::new();
        for _ in 0..HOLDER_WRITE_QUEUE {
            q.try_push(ToHolder::Signal(HolderSignal::Hangup)).unwrap();
        }
        let consumer = q.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            assert_eq!(consumer.pop(), Some(ToHolder::Signal(HolderSignal::Hangup)));
        });
        q.push_final_and_close(
            ToHolder::Close,
            Instant::now() + Duration::from_secs(1),
            "timed out",
        )
        .expect("push_final_and_close should wake once a slot is popped");
        handle.join().unwrap();

        let mut drained = Vec::new();
        while let Some(msg) = q.pop() {
            drained.push(msg);
        }
        assert_eq!(drained.len(), HOLDER_WRITE_QUEUE);
        assert_eq!(drained.last(), Some(&ToHolder::Close));

        // 3. push_final_and_close times out with WouldBlock, clears and closes
        //    the queue so pop() returns None and future pushes fail.
        let q = ToHolderQueue::new();
        for _ in 0..HOLDER_WRITE_QUEUE {
            q.try_push(ToHolder::Signal(HolderSignal::Hangup)).unwrap();
        }
        let err = q
            .push_final_and_close(
                ToHolder::Close,
                Instant::now() + Duration::from_millis(15),
                "timed out queueing Close",
            )
            .expect_err("full queue past deadline must return WouldBlock");
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(q.pop(), None);
        assert_eq!(
            q.try_push(ToHolder::Close).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );

        // 4. push_final_and_close waiting on a full queue wakes with BrokenPipe
        //    when abort() is called (e.g. writer thread exits).
        let q = ToHolderQueue::new();
        for _ in 0..HOLDER_WRITE_QUEUE {
            q.try_push(ToHolder::Signal(HolderSignal::Hangup)).unwrap();
        }
        let aborter = q.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            aborter.abort();
        });
        let err = q
            .push_final_and_close(
                ToHolder::Going { snapshot_seq: 42 },
                Instant::now() + Duration::from_secs(1),
                "timed out",
            )
            .expect_err("abort while waiting must return BrokenPipe");
        handle.join().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }
}
