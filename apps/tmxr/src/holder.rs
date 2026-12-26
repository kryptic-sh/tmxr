//! `tmxr __holder <ENDPOINT>`: a per-pane holder process
//! (`docs/pane-holders.md`).
//!
//! A holder runs one program on a pseudo-terminal and outlives the
//! connections to it: a server connects, authenticates, has the program
//! started, and may go away and come back (across an upgrade or a crash)
//! while the program keeps running and its output keeps going into the
//! holder's ring.
//!
//! - It listens on `ENDPOINT`, owner-only: a socket file `0600` on Unix, a
//!   pipe with the owner-only DACL on Windows. Every accepted connection is
//!   checked with [`verify_peer_is_owner`].
//! - It speaks the versioned [`tmxr_proto::holder`] wire protocol.
//! - What to run comes in a [`ToHolder::Spawn`] over the connection, never
//!   on the command line, which other users can read. A subsequent `Spawn`
//!   replaces the program (`respawn-pane`) in the same holder.
//! - It serves one connection at a time, writing to it through a bounded
//!   writer channel so a slow server never stalls the holder's event loop.
//! - It exits on [`ToHolder::Close`] (or when an orphan timeout expires
//!   while disconnected outside upgrade mode) once the program has ended:
//!   sent a hangup on Unix, then killed if it is still running after
//!   `KILL_GRACE`; terminated on Windows. If the program has not been
//!   reaped by [`CLOSE_WAIT`] the holder exits anyway, with a failure.

use std::collections::{
    HashMap,
    VecDeque,
};
use std::io::{
    self,
    Read as _,
    Write as _,
};
use std::path::Path;
use std::process::{
    Child,
    ExitCode,
    Stdio,
};
use std::sync::mpsc::{
    Receiver,
    RecvTimeoutError,
    Sender,
    SyncSender,
    channel,
    sync_channel,
};
use std::sync::{
    Arc,
    Condvar,
    Mutex,
    PoisonError,
};
use std::thread::JoinHandle;
use std::time::{
    Duration,
    Instant,
};

use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::ListenerExt as _;
use tmxr_proto::holder::{
    DEFAULT_RING_CAPACITY,
    FromHolder,
    HOLDER_PROTOCOL_VERSION,
    HolderCaps,
    HolderSignal,
    ModesRecord,
    OutputRing,
    PipeRequest,
    SpawnRequest,
    ToHolder,
    read_holder_msg,
    write_holder_msg,
};
use tmxr_proto::socket::{
    Access,
    Endpoint,
    verify_peer_is_owner,
};
use tmxr_term::{
    Pty,
    PtyEvent,
    SpawnSpec,
};

/// Hidden subcommand a holder runs as: `tmxr __holder <ENDPOINT>`.
pub const HOLDER_ARG: &str = "__holder";

/// Output kept for a server that connects later: the newest this many bytes.
const RING_BYTES: usize = DEFAULT_RING_CAPACITY;

/// Maximum unacknowledged output bytes before the PTY reader pauses while a
/// server is connected.
const FLOW_WINDOW: u64 = RING_BYTES as u64;

/// Largest piece of the ring sent in one [`FromHolder::Output`] on a
/// [`ToHolder::TakeFrom`].
const REPLAY_PIECE: usize = 64 * 1024;

/// Maximum outbound frames queued for the active connection before a stalled
/// server is dropped.
const CONN_QUEUE: usize = 512;

/// Maximum outbound payload bytes queued for the active connection before a
/// stalled server is dropped.
const CONN_QUEUE_BYTES: usize = 2 * RING_BYTES;

/// Output chunks queued for a `pipe-pane` child before more are dropped.
const PIPE_QUEUE_CHUNKS: usize = 1024;

/// How often a pipe child's waiter thread checks for natural exit when not
/// woken by `Unpipe` or `Close`.
const PIPE_POLL: Duration = Duration::from_millis(50);

/// How long after the program's exit the holder waits for its output
/// stream to end. The exit is reported once the stream has ended, so no
/// output comes after it, or once this has passed, so a stream that does
/// not end cannot hold the report back for good. The stream can outlive the
/// exit:
///
/// - Linux: the program's exit sends its foreground group a hangup but
///   leaves the terminal open, so a child that ignores SIGHUP keeps the
///   stream open and its writes still arrive (`holder_poc`'s
///   `a_child_ignoring_hangups_writes_before_the_exit_is_reported`).
/// - macOS: the terminal is probably revoked when its session leader exits,
///   ending the stream; unverified.
/// - ConPTY: the stream outlives the exit until the pseudo console is
///   closed, which the holder does on the exit.
const EXIT_DRAIN: Duration = Duration::from_secs(1);

/// How long a [`ToHolder::Close`] waits for the program to be reaped before
/// the holder exits anyway, with a failure.
const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// How long a program sent a hangup by [`ToHolder::Close`] has to exit
/// before it is killed (Unix; Windows terminates it at once).
#[cfg(unix)]
const KILL_GRACE: Duration = Duration::from_secs(1);
#[cfg(unix)]
const _: () = assert!(KILL_GRACE.as_millis() < CLOSE_WAIT.as_millis());

/// How long the holder waits for the writer thread (and on Windows, the
/// named pipe's client) to drain queued frames before exiting.
const FLUSH_LIMIT: Duration = Duration::from_secs(5);

/// How long the accept loop waits after a failed accept, so a failure that
/// lasts (no descriptors left) does not spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// The cursor-position query ConPTY sends at start, and the answer the
/// holder gives it: the top-left corner, where a new pane's cursor is.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
const CURSOR_REPLY: &[u8] = b"\x1b[1;1R";

/// What the holder's loop waits for.
enum Event {
    Connected(Stream),
    Msg(u64, ToHolder),
    /// A connection's reader ended.
    Gone(u64),
    /// A connection's writer failed.
    WriteFailed(u64),
    /// A PTY event tagged with the spawn generation that produced it.
    Pty(u64, PtyEvent),
    /// Input read from a `pipe-pane` child's stdout (`-I`).
    PipeInput(u64, Vec<u8>),
    /// A `pipe-pane` child exited on its own.
    PipeExited(u64),
}

/// `tmxr __holder <ENDPOINT>`, given the arguments after `__holder`.
pub fn main(args: &[String]) -> ExitCode {
    let [endpoint] = args else {
        eprintln!("tmxr: usage: tmxr {HOLDER_ARG} <ENDPOINT>");
        return ExitCode::FAILURE;
    };
    #[cfg(unix)]
    tmxr_server::close_inherited_fds();
    let result = Endpoint::resolve(Some(Path::new(endpoint)), None).and_then(|e| run(&e));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tmxr holder: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Serve as a holder at `endpoint` until closed or orphaned past its timeout.
pub fn run(endpoint: &Endpoint) -> io::Result<()> {
    let listener = endpoint.listen(Access::Owner)?;
    let (tx, rx) = channel();
    let accepted = tx.clone();
    std::thread::Builder::new()
        .name("tmxr-holder-accept".into())
        .spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(stream) => {
                        if let Err(e) = verify_peer_is_owner(&stream) {
                            eprintln!("tmxr holder: refused connection: {e}");
                            continue;
                        }
                        if accepted.send(Event::Connected(stream)).is_err() {
                            return;
                        }
                    }
                    // One failed accept does not stop the next.
                    Err(e) => {
                        eprintln!("tmxr holder: accept failed: {e}");
                        std::thread::sleep(ACCEPT_RETRY);
                    }
                }
            }
        })?;
    let result = Holder::new(tx, tmxr_term::pty::CONPTY).serve(&rx);
    let released = endpoint.release();
    result.and(released)
}

#[derive(Debug, PartialEq, Eq)]
enum EnqueueError {
    Full,
    Closed,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CloseMode {
    #[default]
    Open,
    /// Drain remaining queued frames, then exit (caller handles flushing).
    Drain,
    /// Drain remaining queued frames, flush, then hang up the stream.
    DrainAndHangUp,
    /// Exit immediately without draining queued frames.
    Abort,
}

enum RecvOutcome {
    Msg(FromHolder),
    Done { hang_up: bool },
}

fn msg_payload_bytes(msg: &FromHolder) -> usize {
    match msg {
        FromHolder::Output { bytes, .. } => bytes.len(),
        FromHolder::Error(s) => s.len(),
        FromHolder::Hello { tty, .. } => tty.as_ref().map_or(0, String::len),
        FromHolder::TakeFromReply { .. }
        | FromHolder::Eof
        | FromHolder::Exited { .. }
        | FromHolder::PipeEnded => 0,
    }
}

#[derive(Default)]
struct WriteQueueState {
    queue: VecDeque<FromHolder>,
    queued_bytes: usize,
    close_mode: CloseMode,
}

/// Bounded per-connection outbound queue that coalesces contiguous
/// [`FromHolder::Output`] chunks up to [`REPLAY_PIECE`] bytes per frame.
#[derive(Clone, Default)]
struct WriteQueue {
    inner: Arc<(Mutex<WriteQueueState>, Condvar)>,
}

impl WriteQueue {
    fn try_send(&self, msg: FromHolder) -> Result<(), EnqueueError> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.close_mode != CloseMode::Open {
            return Err(EnqueueError::Closed);
        }
        let msg_bytes = msg_payload_bytes(&msg);
        if state.queued_bytes.saturating_add(msg_bytes) > CONN_QUEUE_BYTES {
            return Err(EnqueueError::Full);
        }
        if let FromHolder::Output { seq, bytes } = msg {
            if let Some(FromHolder::Output {
                seq: prev_seq,
                bytes: prev_bytes,
            }) = state.queue.back_mut()
                && prev_seq.checked_add(prev_bytes.len() as u64) == Some(seq)
                && prev_bytes.len() + bytes.len() <= REPLAY_PIECE
            {
                prev_bytes.extend_from_slice(&bytes);
                state.queued_bytes += msg_bytes;
                return Ok(());
            }
            if state.queue.len() >= CONN_QUEUE {
                return Err(EnqueueError::Full);
            }
            state.queue.push_back(FromHolder::Output { seq, bytes });
            state.queued_bytes += msg_bytes;
            cvar.notify_one();
            return Ok(());
        }
        if state.queue.len() >= CONN_QUEUE {
            return Err(EnqueueError::Full);
        }
        state.queue.push_back(msg);
        state.queued_bytes += msg_bytes;
        cvar.notify_one();
        Ok(())
    }

    fn recv(&self) -> RecvOutcome {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.close_mode == CloseMode::Abort {
                return RecvOutcome::Done { hang_up: false };
            }
            if let Some(msg) = state.queue.pop_front() {
                state.queued_bytes = state.queued_bytes.saturating_sub(msg_payload_bytes(&msg));
                return RecvOutcome::Msg(msg);
            }
            match state.close_mode {
                CloseMode::Open => {
                    state = cvar.wait(state).unwrap_or_else(PoisonError::into_inner);
                }
                CloseMode::Drain | CloseMode::Abort => {
                    return RecvOutcome::Done { hang_up: false };
                }
                CloseMode::DrainAndHangUp => return RecvOutcome::Done { hang_up: true },
            }
        }
    }

    fn close_drain(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.close_mode == CloseMode::Open {
            state.close_mode = CloseMode::Drain;
            cvar.notify_all();
        }
    }

    fn close_drain_and_hang_up(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.close_mode == CloseMode::Open {
            state.close_mode = CloseMode::DrainAndHangUp;
            cvar.notify_all();
        }
    }

    fn close_abort(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.close_mode = CloseMode::Abort;
        state.queue.clear();
        state.queued_bytes = 0;
        cvar.notify_all();
    }

    /// Abort the queue only if it is still open; returns `true` when it
    /// transitioned from `Open` to `Abort`.
    fn close_abort_if_open(&self) -> bool {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.close_mode != CloseMode::Open {
            return false;
        }
        state.close_mode = CloseMode::Abort;
        state.queue.clear();
        state.queued_bytes = 0;
        cvar.notify_all();
        true
    }
}

/// The current connection, written by its own bounded writer thread.
struct Conn {
    id: u64,
    stream: Arc<Stream>,
    queue: WriteQueue,
    writer: Option<JoinHandle<()>>,
    /// The number from which output is sent; `None` until `TakeFrom`.
    from: Option<u64>,
    /// Whether [`FromHolder::Eof`] has already been sent on this connection.
    eof_sent: bool,
    /// Whether [`FromHolder::Exited`] has already been sent on this connection.
    exit_sent: bool,
}

impl Conn {
    fn abort_and_hang_up(self) {
        self.queue.close_abort();
        hang_up(&self.stream);
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if self.queue.close_abort_if_open() {
            hang_up(&self.stream);
        }
    }
}

/// Shared flow-control gate between the holder loop and the PTY reader thread.
///
/// The holder loop only updates state and notifies; only the PTY reader thread
/// waits, so the holder loop can never block.
#[derive(Default)]
struct FlowState {
    connected: bool,
    going: Option<u64>,
    ack_seq: u64,
    ring_next: u64,
    closed: bool,
}

#[derive(Default)]
struct FlowGate {
    state: Mutex<FlowState>,
    changed: Condvar,
}

impl FlowGate {
    fn wait_if_paused(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while !state.closed && Self::should_pause(&state) {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    const fn should_pause(state: &FlowState) -> bool {
        if let Some(snapshot_seq) = state.going {
            return state.ring_next.saturating_sub(snapshot_seq) >= RING_BYTES as u64;
        }
        if state.connected {
            return state.ring_next.saturating_sub(state.ack_seq) >= FLOW_WINDOW;
        }
        false
    }

    fn update(&self, f: impl FnOnce(&mut FlowState)) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut state);
        self.changed.notify_all();
    }

    fn set_connected(&self, connected: bool) {
        self.update(|s| s.connected = connected);
    }

    fn set_ring_next(&self, ring_next: u64) {
        self.update(|s| s.ring_next = ring_next);
    }

    fn set_ack(&self, seq: u64) {
        self.update(|s| s.ack_seq = s.ack_seq.max(seq));
    }

    fn set_going(&self, going: Option<u64>) {
        self.update(|s| s.going = going);
    }

    fn on_take_from(&self, seq: u64) {
        self.update(|s| {
            s.going = None;
            s.ack_seq = s.ack_seq.max(seq);
        });
    }

    fn close(&self) {
        self.update(|s| s.closed = true);
    }
}

/// Signal sent from the holder loop to a pipe child's waiter thread to stop
/// and reap it.
#[derive(Default)]
struct PipeStop {
    stopped: bool,
    kill: bool,
}

/// An active `pipe-pane` child process managed by the holder.
struct HolderPipe {
    id: u64,
    tx: Option<SyncSender<Vec<u8>>>,
    input: bool,
    stop: Arc<(Mutex<PipeStop>, Condvar)>,
}

impl HolderPipe {
    fn open(id: u64, req: &PipeRequest, events: Sender<Event>) -> io::Result<Self> {
        let Some((program, args)) = req.argv.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe command is empty",
            ));
        };
        let piped = |on: bool| if on { Stdio::piped() } else { Stdio::null() };
        let mut cmd = tmxr_term::child::command(program);
        cmd.args(args)
            .stdin(piped(req.out))
            .stdout(piped(req.input))
            .stderr(Stdio::null());
        if let Some(cwd) = &req.cwd {
            cmd.current_dir(cwd);
        }
        for (k, v) in &req.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn()?;

        let tx = match child.stdin.take() {
            Some(mut stdin) => {
                let (tx, rx) = sync_channel::<Vec<u8>>(PIPE_QUEUE_CHUNKS);
                std::thread::Builder::new()
                    .name(format!("tmxr-holder-pipe-out-{id}"))
                    .spawn(move || {
                        for chunk in rx {
                            if stdin
                                .write_all(&chunk)
                                .and_then(|()| stdin.flush())
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .map_err(|e| abandon_pipe(&mut child, e))?;
                Some(tx)
            }
            None => None,
        };

        let mut in_reader = if let Some(mut stdout) = child.stdout.take() {
            let input_events = events.clone();
            let handle = std::thread::Builder::new()
                .name(format!("tmxr-holder-pipe-in-{id}"))
                .spawn(move || {
                    let mut buf = [0u8; 8192];
                    while let Ok(n) = stdout.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        if input_events
                            .send(Event::PipeInput(id, buf[..n].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .map_err(|e| abandon_pipe(&mut child, e))?;
            Some(handle)
        } else {
            None
        };

        let stop = Arc::new((Mutex::new(PipeStop::default()), Condvar::new()));
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let wait_child = Arc::clone(&child_slot);
        let wait_stop = Arc::clone(&stop);
        let waiter = std::thread::Builder::new()
            .name(format!("tmxr-holder-pipe-wait-{id}"))
            .spawn(move || {
                let Some(mut child) = wait_child
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                else {
                    return;
                };
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => {
                            if let Some(handle) = in_reader.take() {
                                let _ = handle.join();
                            }
                            let _ = events.send(Event::PipeExited(id));
                            return;
                        }
                        Ok(None) => {}
                    }
                    let (lock, cvar) = &*wait_stop;
                    let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let guard = if guard.stopped {
                        guard
                    } else {
                        cvar.wait_timeout(guard, PIPE_POLL)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0
                    };
                    if guard.stopped {
                        let kill = guard.kill;
                        drop(guard);
                        if kill {
                            let _ = child.kill();
                        }
                        let _ = child.wait();
                        return;
                    }
                }
            });
        if let Err(e) = waiter {
            if let Some(mut child) = child_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                return Err(abandon_pipe(&mut child, e));
            }
            return Err(e);
        }

        Ok(Self {
            id,
            tx,
            input: req.input,
            stop,
        })
    }

    fn send(&self, bytes: &[u8]) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(bytes.to_vec());
        }
    }

    fn stop(mut self, force_kill: bool) {
        let had_stdin = self.tx.take().is_some();
        let (lock, cvar) = &*self.stop;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.stopped = true;
        guard.kill = force_kill || self.input || !had_stdin;
        cvar.notify_all();
    }
}

fn abandon_pipe(child: &mut Child, e: io::Error) -> io::Error {
    let _ = child.kill();
    let _ = child.wait();
    e
}

struct Holder {
    events: Sender<Event>,
    ring: OutputRing,
    flow: Arc<FlowGate>,
    conpty: bool,
    query: StartupQuery,
    conn: Option<Conn>,
    /// Connections awaiting an authenticating `ToHolder::Hello` before they
    /// can replace `conn`.
    pending: HashMap<u64, Conn>,
    /// Monotonic id assigned to each accepted connection.
    next_conn_id: u64,
    /// The newest authenticated connection's id. Only its messages are
    /// handled, and they still are after writing to it failed and it was
    /// dropped as [`Holder::conn`], so input it sent just before going counts.
    /// Once a newer authenticated connection takes over, whatever an older one
    /// sent and was not yet handled (an `Input`, a `Close`) is dropped as
    /// stale.
    newest: u64,
    /// Protocol version negotiated with the active connection.
    negotiated_version: u16,
    /// Ownership token presented by the server in `Hello`.
    token: Option<[u8; 16]>,
    /// Orphan timeout configured by the server (`pane-holder-timeout`).
    orphan_timeout_ms: Option<u64>,
    /// Deadline after which an orphaned holder shuts down.
    orphan_until: Option<Instant>,
    /// Upgrade mode: snapshot sequence number from which bytes must be kept
    /// and while which the orphan timeout is paused.
    going: Option<u64>,
    /// Latest input-affecting emulator modes reported by the server.
    modes: Option<(u64, ModesRecord)>,
    /// Generation counter for spawned PTYs, so stale events from a replaced
    /// PTY are ignored.
    pty_gen: u64,
    pty: Option<Pty>,
    pid: Option<u32>,
    tty: Option<String>,
    spawn_id: u64,
    pane_id: u32,
    /// The program's exit, once the waiter has seen it.
    exit: Option<(Option<u32>, Option<i32>)>,
    /// The output stream has ended, or [`EXIT_DRAIN`] has passed since the
    /// exit.
    drained: bool,
    /// When [`EXIT_DRAIN`] ends.
    drain_until: Option<Instant>,
    /// When a `Close` (or orphan shutdown) gives up waiting for the program.
    close_until: Option<Instant>,
    /// When a `Close` kills a program that did not exit on the hangup.
    #[cfg(unix)]
    kill_at: Option<Instant>,
    /// Generation counter for `pipe-pane` children.
    pipe_gen: u64,
    pipe: Option<HolderPipe>,
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.flow.close();
        if let Some(pipe) = self.pipe.take() {
            pipe.stop(true);
        }
    }
}

impl Holder {
    fn new(events: Sender<Event>, conpty: bool) -> Self {
        Self {
            events,
            ring: OutputRing::with_capacity(RING_BYTES),
            flow: Arc::new(FlowGate::default()),
            conpty,
            query: StartupQuery::new(conpty),
            conn: None,
            pending: HashMap::new(),
            next_conn_id: 0,
            newest: 0,
            negotiated_version: HOLDER_PROTOCOL_VERSION,
            token: None,
            orphan_timeout_ms: None,
            orphan_until: None,
            going: None,
            modes: None,
            pty_gen: 0,
            pty: None,
            pid: None,
            tty: None,
            spawn_id: 0,
            pane_id: 0,
            exit: None,
            drained: false,
            drain_until: None,
            close_until: None,
            #[cfg(unix)]
            kill_at: None,
            pipe_gen: 0,
            pipe: None,
        }
    }

    /// Handle events until the holder is done.
    fn serve(&mut self, events: &Receiver<Event>) -> io::Result<()> {
        loop {
            #[cfg(unix)]
            let kill_at = self.kill_at;
            #[cfg(windows)]
            let kill_at = None;
            let deadline = [
                self.drain_until,
                self.close_until,
                self.orphan_until,
                kill_at,
            ]
            .into_iter()
            .flatten()
            .min();
            let event = match deadline {
                Some(at) => match events.recv_timeout(at.saturating_duration_since(Instant::now()))
                {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                },
                None => match events.recv() {
                    Ok(event) => Some(event),
                    Err(_) => return Ok(()),
                },
            };
            let done = match event {
                Some(event) => self.handle(event)?,
                None => self.deadline_passed()?,
            };
            if done {
                return Ok(());
            }
        }
    }

    /// Handle one event; `true` when the holder is done.
    fn handle(&mut self, event: Event) -> io::Result<bool> {
        match event {
            Event::Connected(stream) => {
                self.connect(stream);
                Ok(false)
            }
            Event::Msg(id, msg) => {
                if self.pending.contains_key(&id) {
                    self.handle_pending_msg(id, msg);
                    Ok(false)
                } else if id == self.newest {
                    self.message(msg)
                } else {
                    // From a connection a newer one replaced or rejected.
                    Ok(false)
                }
            }
            Event::Gone(id) | Event::WriteFailed(id) => {
                if let Some(conn) = self.pending.remove(&id) {
                    conn.abort_and_hang_up();
                }
                if self.conn.as_ref().is_some_and(|c| c.id == id) {
                    self.drop_conn();
                }
                Ok(false)
            }
            Event::Pty(generation, _) if generation != self.pty_gen => Ok(false),
            Event::Pty(_, PtyEvent::Output(bytes)) => {
                let (bytes, answer) = self.query.filter(&bytes);
                if answer {
                    self.write_program(CURSOR_REPLY);
                }
                self.output(&bytes);
                Ok(false)
            }
            Event::Pty(_, PtyEvent::Eof) => {
                let held = self.query.finish();
                self.output(&held);
                self.drained = true;
                self.drain_until = None;
                self.maybe_report_eof_and_exit();
                Ok(false)
            }
            Event::Pty(_, PtyEvent::Exited { code, signal }) => {
                self.exit = Some((code, signal));
                if self.close_until.is_some() {
                    self.pty = None;
                    self.flush_conn();
                    return Ok(true);
                }
                // Closing the terminal ends a ConPTY's output stream, which
                // it does not end for the program's exit; on Unix the stream
                // ends once every holder of the terminal has closed it.
                self.pty = None;
                if !self.drained {
                    self.drain_until = Some(Instant::now() + EXIT_DRAIN);
                }
                self.maybe_report_eof_and_exit();
                Ok(false)
            }
            Event::PipeInput(id, bytes) => {
                if self.pipe.as_ref().is_some_and(|p| p.id == id) {
                    self.write_program(&bytes);
                }
                Ok(false)
            }
            Event::PipeExited(id) => {
                if self.pipe.as_ref().is_some_and(|p| p.id == id) {
                    self.pipe = None;
                    self.send(FromHolder::PipeEnded);
                }
                Ok(false)
            }
        }
    }

    /// A deadline passed: the exit's drain, an orphan timeout, or a `Close`'s
    /// grace or wait; `true` when the holder is done.
    fn deadline_passed(&mut self) -> io::Result<bool> {
        let now = Instant::now();
        if self.close_until.is_some_and(|at| at <= now) {
            return Err(io::Error::other(format!(
                "the program ({}) had not ended {CLOSE_WAIT:?} after Close",
                self.pid
                    .map_or_else(|| "no pid".to_owned(), |p| p.to_string())
            )));
        }
        #[cfg(unix)]
        if self.kill_at.is_some_and(|at| at <= now) {
            self.kill_at = None;
            self.kill_hard();
        }
        if self.orphan_until.is_some_and(|at| at <= now) {
            self.orphan_until = None;
            return self.begin_close();
        }
        if self.drain_until.is_some_and(|at| at <= now) {
            self.drain_until = None;
            self.drained = true;
            self.maybe_report_eof_and_exit();
        }
        Ok(false)
    }

    /// Kill a closed program that ignored its hangup. Only while its exit
    /// has not been seen: until then the waiter has not reported it reaped,
    /// so its pid is still its own (short of the moment between the reap
    /// and the report).
    #[cfg(unix)]
    fn kill_hard(&self) {
        let Some(pid) = self.pid.and_then(|p| libc::pid_t::try_from(p).ok()) else {
            return;
        };
        if self.exit.is_some() {
            return;
        }
        // SAFETY: kill takes no pointers.
        if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
            eprintln!(
                "tmxr holder: could not kill the program: {}",
                io::Error::last_os_error()
            );
        }
    }

    /// Accept a new connection into `pending` until it authenticates with
    /// [`ToHolder::Hello`]. One the holder cannot start reader/writer threads
    /// for is dropped, and the current connection goes on being served.
    fn connect(&mut self, stream: Stream) {
        self.next_conn_id += 1;
        let id = self.next_conn_id;
        let stream = Arc::new(stream);

        let queue = WriteQueue::default();
        let write_queue = queue.clone();
        let write_stream = Arc::clone(&stream);
        let write_events = self.events.clone();
        let writer = match std::thread::Builder::new()
            .name(format!("tmxr-holder-write-{id}"))
            .spawn(move || {
                loop {
                    match write_queue.recv() {
                        RecvOutcome::Msg(msg) => {
                            if let Err(e) = write_holder_msg(&mut &*write_stream, &msg) {
                                eprintln!("tmxr holder: connection {id} write failed: {e}");
                                write_queue.close_abort();
                                hang_up(&write_stream);
                                let _ = write_events.send(Event::WriteFailed(id));
                                return;
                            }
                        }
                        RecvOutcome::Done {
                            hang_up: do_hang_up,
                        } => {
                            if do_hang_up {
                                flush(&write_stream);
                                hang_up(&write_stream);
                            }
                            return;
                        }
                    }
                }
            }) {
            Ok(handle) => handle,
            Err(e) => {
                eprintln!("tmxr holder: could not start writer for connection {id}: {e}");
                return;
            }
        };

        let recv = Arc::clone(&stream);
        let read_events = self.events.clone();
        let reader = std::thread::Builder::new()
            .name(format!("tmxr-holder-read-{id}"))
            .spawn(move || {
                loop {
                    match read_holder_msg::<_, ToHolder>(&mut &*recv) {
                        Ok(Some(msg)) => {
                            if read_events.send(Event::Msg(id, msg)).is_err() {
                                return;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            eprintln!("tmxr holder: connection {id} read ended: {e}");
                            break;
                        }
                    }
                }
                // The holder's loop may be gone already; then nobody needs
                // to know.
                let _ = read_events.send(Event::Gone(id));
            });
        if let Err(e) = reader {
            queue.close_abort();
            hang_up(&stream);
            eprintln!("tmxr holder: could not serve connection {id}: {e}");
            return;
        }

        self.pending.insert(
            id,
            Conn {
                id,
                stream,
                queue,
                writer: Some(writer),
                from: None,
                eof_sent: false,
                exit_sent: false,
            },
        );
    }

    /// Authenticate a pending connection on its first message (`ToHolder::Hello`).
    /// Non-`Hello` messages or mismatched tokens receive `FromHolder::Error`
    /// and are dropped without disturbing the current authenticated connection.
    fn handle_pending_msg(&mut self, id: u64, msg: ToHolder) {
        let Some(conn) = self.pending.remove(&id) else {
            return;
        };
        let ToHolder::Hello {
            version,
            caps,
            token,
            orphan_timeout_ms,
        } = msg
        else {
            let _ = conn.queue.try_send(FromHolder::Error(
                "unauthenticated connection: expected Hello".into(),
            ));
            conn.queue.close_drain_and_hang_up();
            return;
        };
        if let Some(expected) = self.token
            && token != expected
        {
            let _ = conn
                .queue
                .try_send(FromHolder::Error("invalid holder token".into()));
            conn.queue.close_drain_and_hang_up();
            return;
        }
        self.token = Some(token);
        self.negotiated_version = version.min(HOLDER_PROTOCOL_VERSION);
        let _ = caps.intersection(HolderCaps::NONE);
        self.orphan_timeout_ms = orphan_timeout_ms;
        self.orphan_until = None;
        self.newest = id;
        if let Some(old) = self.conn.replace(conn) {
            old.abort_and_hang_up();
        }
        self.flow.set_connected(true);
        self.send_hello();
    }

    fn drop_conn(&mut self) {
        if let Some(conn) = self.conn.take() {
            conn.abort_and_hang_up();
        }
        self.flow.set_connected(false);
        self.start_orphan_timer_if_needed();
    }

    fn start_orphan_timer_if_needed(&mut self) {
        if self.conn.is_none()
            && self.going.is_none()
            && self.close_until.is_none()
            && self.orphan_until.is_none()
            && let Some(ms) = self.orphan_timeout_ms
        {
            self.orphan_until = Some(Instant::now() + Duration::from_millis(ms));
        }
    }

    /// Handle a message from the current connection; `true` when the
    /// holder is done.
    fn message(&mut self, msg: ToHolder) -> io::Result<bool> {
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
                    self.send(FromHolder::Error("invalid holder token".into()));
                    if let Some(conn) = self.conn.take() {
                        conn.queue.close_drain_and_hang_up();
                    }
                    self.flow.set_connected(false);
                    self.start_orphan_timer_if_needed();
                    return Ok(false);
                }
                self.negotiated_version = version.min(HOLDER_PROTOCOL_VERSION);
                let _ = caps.intersection(HolderCaps::NONE);
                self.token = Some(token);
                self.orphan_timeout_ms = orphan_timeout_ms;
                self.orphan_until = None;
                self.send_hello();
            }
            ToHolder::Spawn(req) => self.spawn(req),
            ToHolder::Input(bytes) => self.write_program(&bytes),
            ToHolder::Resize {
                cols,
                rows,
                pixel_width,
                pixel_height,
            } => {
                if let Some(pty) = &self.pty
                    && let Err(e) = pty.resize(rows, cols, pixel_width, pixel_height)
                {
                    eprintln!("tmxr holder: resize failed: {e}");
                }
            }
            ToHolder::Signal(signal) => self.signal(signal),
            ToHolder::TakeFrom { seq } => {
                self.going = None;
                self.flow.on_take_from(seq);
                let oldest = self.ring.start();
                let next = self.ring.next();
                if !self.send(FromHolder::TakeFromReply { oldest, next }) {
                    return Ok(false);
                }
                let (mut at, bytes) = self.ring.from(seq);
                for piece in bytes.chunks(REPLAY_PIECE) {
                    if !self.send(FromHolder::Output {
                        seq: at,
                        bytes: piece.to_vec(),
                    }) {
                        return Ok(false);
                    }
                    at += piece.len() as u64;
                }
                if let Some(conn) = &mut self.conn {
                    conn.from = Some(seq.max(next));
                }
                self.maybe_report_eof_and_exit();
            }
            ToHolder::Modes { seq, record } => {
                self.modes = Some((seq, record));
            }
            ToHolder::Ack { seq } => {
                self.flow.set_ack(seq);
            }
            ToHolder::Pipe(req) => {
                if let Some(pipe) = self.pipe.take() {
                    pipe.stop(false);
                }
                self.pipe_gen += 1;
                let id = self.pipe_gen;
                match HolderPipe::open(id, &req, self.events.clone()) {
                    Ok(pipe) => self.pipe = Some(pipe),
                    Err(e) => {
                        let error = format!("could not start pipe {:?}: {e}", req.argv);
                        self.send(FromHolder::Error(error));
                        self.send(FromHolder::PipeEnded);
                    }
                }
            }
            ToHolder::Unpipe => {
                if let Some(pipe) = self.pipe.take() {
                    pipe.stop(false);
                }
            }
            ToHolder::Going { snapshot_seq } => {
                self.going = Some(snapshot_seq);
                self.orphan_until = None;
                self.flow.set_going(Some(snapshot_seq));
            }
            ToHolder::Close => return self.begin_close(),
        }
        Ok(false)
    }

    fn spawn(&mut self, req: SpawnRequest) {
        let spec = SpawnSpec {
            argv: req.argv,
            cwd: req.cwd,
            env: req.env,
            env_remove: req.unset_env,
            rows: req.rows,
            cols: req.cols,
            pixel_width: req.pixel_width,
            pixel_height: req.pixel_height,
            login_shell: req.login_shell,
        };
        let next_gen = self.pty_gen + 1;
        let events = self.events.clone();
        let flow = Arc::clone(&self.flow);
        let sink: Arc<dyn Fn(PtyEvent) + Send + Sync> = Arc::new(move |e| {
            if matches!(e, PtyEvent::Output(_)) {
                flow.wait_if_paused();
            }
            // The holder's loop is gone only when it is exiting.
            let _ = events.send(Event::Pty(next_gen, e));
        });
        match Pty::spawn(&spec, sink) {
            Ok(pty) => {
                if let Some(mut old_pty) = self.pty.take() {
                    let _ = old_pty.kill();
                }
                self.pty_gen = next_gen;
                self.pid = pty.pid();
                self.tty = pty.tty_name().map(|p| p.to_string_lossy().into_owned());
                self.spawn_id = req.spawn_id;
                self.pane_id = req.pane_id;
                self.pty = Some(pty);
                self.exit = None;
                self.drained = false;
                self.drain_until = None;
                self.modes = None;
                self.going = None;
                self.query = StartupQuery::new(self.conpty);
                if let Some(conn) = &mut self.conn {
                    conn.eof_sent = false;
                    conn.exit_sent = false;
                }
                self.flow.on_take_from(self.ring.next());
                self.send_hello();
            }
            Err(e) => {
                let error = format!("could not start pane: {e}");
                self.send(FromHolder::Error(error));
            }
        }
    }

    fn signal(&mut self, signal: HolderSignal) {
        match signal {
            HolderSignal::Hangup => {
                if let Some(pty) = &mut self.pty
                    && let Err(e) = pty.kill()
                {
                    eprintln!("tmxr holder: could not signal the program: {e}");
                }
            }
            HolderSignal::Kill => {
                #[cfg(unix)]
                self.kill_hard();
                #[cfg(windows)]
                if let Some(pty) = &mut self.pty
                    && let Err(e) = pty.kill()
                {
                    eprintln!("tmxr holder: could not kill the program: {e}");
                }
            }
        }
    }

    fn begin_close(&mut self) -> io::Result<bool> {
        self.flow.close();
        self.orphan_until = None;
        if let Some(pipe) = self.pipe.take() {
            pipe.stop(true);
        }
        let Some(pty) = &mut self.pty else {
            self.flush_conn();
            return Ok(true);
        };
        if let Err(e) = pty.kill() {
            eprintln!("tmxr holder: could not end the program: {e}");
        }
        let now = Instant::now();
        self.close_until = Some(now + CLOSE_WAIT);
        #[cfg(unix)]
        {
            self.kill_at = Some(now + KILL_GRACE);
        }
        Ok(false)
    }

    /// Queue bytes for the program. Once it has exited they go nowhere, and
    /// its exit is reported by the waiter.
    fn write_program(&mut self, bytes: &[u8]) {
        if let Some(pty) = &mut self.pty
            && let Err(e) = pty.write(bytes)
        {
            eprintln!("tmxr holder: the program's input is closed: {e}");
        }
    }

    /// Keep output in the ring, feed any active pipe, and send it on if the
    /// connection takes it.
    fn output(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(pipe) = &self.pipe {
            pipe.send(bytes);
        }
        let seq = self.ring.push(bytes, self.going);
        self.flow.set_ring_next(self.ring.next());
        let Some(from) = self.conn.as_ref().and_then(|c| c.from) else {
            return;
        };
        let end = seq + bytes.len() as u64;
        if end <= from {
            return;
        }
        let skip = usize::try_from(from.saturating_sub(seq)).unwrap_or(bytes.len());
        self.send(FromHolder::Output {
            seq: seq.max(from),
            bytes: bytes[skip..].to_vec(),
        });
    }

    fn send_hello(&mut self) {
        let hello = FromHolder::Hello {
            version: self.negotiated_version,
            caps: HolderCaps::NONE,
            bundled_conpty: tmxr_term::emulator::passthrough_supported(),
            pid: self.pid,
            tty: self.tty.clone(),
            spawn_id: self.spawn_id,
            pane_id: self.pane_id,
            ring_oldest: self.ring.start(),
            ring_next: self.ring.next(),
            modes: self.modes.clone(),
            piping: self.pipe.is_some(),
        };
        self.send(hello);
    }

    /// Report `Eof` and `Exited` to a connection taking output once the output
    /// stream has drained. The holder stays alive so the server can either
    /// `Spawn` again (`respawn-pane`) or `Close`.
    fn maybe_report_eof_and_exit(&mut self) {
        if !self.drained {
            return;
        }
        let (taking, eof_sent, exit_sent) = match &self.conn {
            Some(conn) => (conn.from.is_some(), conn.eof_sent, conn.exit_sent),
            None => return,
        };
        if !taking {
            return;
        }
        if !eof_sent {
            if !self.send(FromHolder::Eof) {
                return;
            }
            if let Some(conn) = &mut self.conn {
                conn.eof_sent = true;
            }
        }
        if let Some((code, signal)) = self.exit
            && !exit_sent
            && self.send(FromHolder::Exited { code, signal })
            && let Some(conn) = &mut self.conn
        {
            conn.exit_sent = true;
        }
    }

    /// Queue a message for the current connection's writer thread; a stalled
    /// or broken connection is dropped without blocking the holder loop.
    fn send(&mut self, msg: FromHolder) -> bool {
        let Some(conn) = &self.conn else {
            return false;
        };
        match conn.queue.try_send(msg) {
            Ok(()) => true,
            Err(EnqueueError::Full) => {
                eprintln!(
                    "tmxr holder: connection {} write queue full; dropping",
                    conn.id
                );
                self.drop_conn();
                false
            }
            Err(EnqueueError::Closed) => {
                self.drop_conn();
                false
            }
        }
    }

    /// Drain the active connection's writer thread (and on Windows, wait for
    /// the client to read the named pipe) up to [`FLUSH_LIMIT`].
    fn flush_conn(&mut self) {
        let Some(mut conn) = self.conn.take() else {
            return;
        };
        conn.queue.close_drain();
        if let Some(handle) = conn.writer.take() {
            let deadline = Instant::now() + FLUSH_LIMIT;
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
        flush(&conn.stream);
    }
}

/// End the connection both ways without waiting for the peer to read buffered
/// data, waking any blocked reader or writer thread and delivering EOF to the
/// peer.
#[cfg(unix)]
fn hang_up(stream: &Stream) {
    use std::os::fd::{
        AsFd as _,
        AsRawFd as _,
    };
    let Stream::UdSocket(socket) = stream;
    // SAFETY: `shutdown` takes no pointers and names the socket `stream` keeps
    // open for the call.
    let _ = unsafe { libc::shutdown(socket.as_fd().as_raw_fd(), libc::SHUT_RDWR) };
}

/// Disconnect the named pipe server end directly without flushing (flushing
/// blocks indefinitely on a stalled client), waking any blocked reader or
/// writer thread and delivering EOF to the peer.
#[cfg(windows)]
fn hang_up(stream: &Stream) {
    use std::os::windows::io::{
        AsHandle as _,
        AsRawHandle as _,
    };
    use windows_sys::Win32::System::Pipes::DisconnectNamedPipe;
    let Stream::NamedPipe(pipe) = stream;
    // SAFETY: `DisconnectNamedPipe` takes only the pipe's handle, which
    // `stream` keeps open for the call.
    let _ = unsafe { DisconnectNamedPipe(pipe.as_handle().as_raw_handle()) };
}

/// Nothing to wait for before exiting: a Unix socket keeps what was sent
/// for its peer after the sender has gone.
#[cfg(unix)]
fn flush(_: &Arc<Stream>) {}

/// Wait, for at most [`FLUSH_LIMIT`], until the peer has read everything
/// sent: a named pipe's server end closing discards what its client has not
/// read, and interprocess's own `flush` of a local socket does nothing.
/// `FlushFileBuffers` waits as long as the client does not read, so it runs
/// on a thread of its own, left behind if the limit passes.
#[cfg(windows)]
fn flush(stream: &Arc<Stream>) {
    let (done, flushed) = channel();
    let stream = Arc::clone(stream);
    let spawned = std::thread::Builder::new()
        .name("tmxr-holder-flush".into())
        .spawn(move || {
            let Stream::NamedPipe(pipe) = &*stream;
            // Nobody receives this once the holder has stopped waiting.
            let _ = done.send(pipe.inner().flush());
        });
    if let Err(e) = spawned {
        eprintln!("tmxr holder: could not flush the pipe: {e}");
        return;
    }
    match flushed.recv_timeout(FLUSH_LIMIT) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("tmxr holder: pipe not flushed: {e}"),
        Err(_) => eprintln!("tmxr holder: the pipe was not read within {FLUSH_LIMIT:?}"),
    }
}

/// Finds ConPTY's first [`CURSOR_QUERY`] in the output and takes it out,
/// so the holder answers it and no server ever sees it (the plan's
/// "ConPTY startup query"). Until it is found, a tail that could be the
/// start of one is held back for the next read. It takes the first one
/// anywhere in the stream, relying on ConPTY sending its own before any of
/// the program's output, which it does when created inheriting the cursor
/// (`PSEUDOCONSOLE_INHERIT_CURSOR`, as portable-pty 0.9.0 creates it);
/// otherwise a program's own first query would be swallowed.
#[derive(Debug)]
struct StartupQuery {
    pending: bool,
    held: Vec<u8>,
}

impl StartupQuery {
    fn new(pending: bool) -> Self {
        Self {
            pending,
            held: Vec::new(),
        }
    }

    /// The output to keep, and whether the query was in it.
    fn filter(&mut self, bytes: &[u8]) -> (Vec<u8>, bool) {
        if !self.pending {
            return (bytes.to_vec(), false);
        }
        let mut data = std::mem::take(&mut self.held);
        data.extend_from_slice(bytes);
        if let Some(at) = data
            .windows(CURSOR_QUERY.len())
            .position(|w| w == CURSOR_QUERY)
        {
            self.pending = false;
            data.drain(at..at + CURSOR_QUERY.len());
            return (data, true);
        }
        let keep = (1..CURSOR_QUERY.len())
            .rev()
            .find(|&n| data.ends_with(&CURSOR_QUERY[..n]))
            .unwrap_or(0);
        self.held = data.split_off(data.len() - keep);
        (data, false)
    }

    /// The output stream ended: whatever was held back.
    fn finish(&mut self) -> Vec<u8> {
        self.pending = false;
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_numbers_bytes_and_keeps_the_newest() {
        let mut ring = OutputRing::with_capacity(RING_BYTES);
        assert_eq!(ring.push(b"abc", None), 0);
        assert_eq!(ring.push(b"de", None), 3);
        assert_eq!(ring.from(0), (0, b"abcde".to_vec()));
        assert_eq!(ring.from(3), (3, b"de".to_vec()));
        assert_eq!(ring.from(9), (5, Vec::new()));

        let big = vec![b'x'; RING_BYTES];
        assert_eq!(ring.push(&big, None), 5);
        assert_eq!(ring.start(), 5);
        assert_eq!(ring.next(), 5 + RING_BYTES as u64);
        // Older than the oldest kept: from the oldest kept.
        let (first, bytes) = ring.from(0);
        assert_eq!((first, bytes.len()), (5, RING_BYTES));
        assert!(bytes.iter().all(|&b| b == b'x'));
    }

    #[test]
    fn the_ring_respects_keep_from_in_going_mode() {
        let mut ring = OutputRing::with_capacity(RING_BYTES);
        assert_eq!(ring.push(b"0123456789", None), 0);
        let big = vec![b'y'; RING_BYTES];
        // Keep everything from seq 4 onwards: only 0..4 may be evicted.
        assert_eq!(ring.push(&big, Some(4)), 10);
        assert_eq!(ring.start(), 4);
        assert_eq!(ring.next(), 10 + RING_BYTES as u64);
        let (first, bytes) = ring.from(4);
        assert_eq!(first, 4);
        assert_eq!(&bytes[..6], b"456789");
        assert_eq!(bytes.len(), 6 + RING_BYTES);
    }

    #[test]
    fn the_first_cursor_query_is_taken_out_even_split() {
        let mut q = StartupQuery::new(true);
        assert_eq!(q.filter(b"\x1b[?25l\x1b["), (b"\x1b[?25l".to_vec(), false));
        assert_eq!(q.filter(b"6nhi"), (b"hi".to_vec(), true));
        // Only the first.
        assert_eq!(q.filter(b"\x1b[6n"), (b"\x1b[6n".to_vec(), false));

        let mut q = StartupQuery::new(true);
        assert_eq!(q.filter(b"a\x1b[6nb"), (b"ab".to_vec(), true));

        let mut q = StartupQuery::new(true);
        assert_eq!(q.filter(b"x\x1b"), (b"x".to_vec(), false));
        assert_eq!(q.finish(), b"\x1b".to_vec());

        let mut q = StartupQuery::new(false);
        assert_eq!(q.filter(b"\x1b[6n"), (b"\x1b[6n".to_vec(), false));
    }

    #[test]
    fn write_queue_coalesces_contiguous_output_and_enforces_bounds() {
        // 1. 1,000 tiny contiguous chunks coalesce into a few frames <= REPLAY_PIECE
        //    without hitting Full.
        let q = WriteQueue::default();
        let chunk = vec![b'a'; 100];
        let mut seq = 0u64;
        for _ in 0..1000 {
            q.try_send(FromHolder::Output {
                seq,
                bytes: chunk.clone(),
            })
            .expect("contiguous tiny chunks should coalesce without hitting Full");
            seq += chunk.len() as u64;
        }
        q.close_drain();

        let mut frames = Vec::new();
        while let RecvOutcome::Msg(msg) = q.recv() {
            frames.push(msg);
        }
        // 100,000 bytes with REPLAY_PIECE = 65,536 -> 2 frames (65,500 + 34,500).
        assert_eq!(frames.len(), 2);
        let mut next_seq = 0u64;
        let mut total_bytes = 0usize;
        for frame in frames {
            let FromHolder::Output { seq: fseq, bytes } = frame else {
                panic!("expected Output frame");
            };
            assert_eq!(fseq, next_seq);
            assert!(bytes.len() <= REPLAY_PIECE);
            assert!(bytes.iter().all(|&b| b == b'a'));
            next_seq += bytes.len() as u64;
            total_bytes += bytes.len();
        }
        assert_eq!(total_bytes, 100_000);
        assert_eq!(next_seq, 100_000);

        // 2. Non-contiguous Output frames and non-Output frames are not coalesced.
        let q = WriteQueue::default();
        q.try_send(FromHolder::Output {
            seq: 0,
            bytes: b"ab".to_vec(),
        })
        .unwrap();
        // Gap: seq 5 != 0 + 2
        q.try_send(FromHolder::Output {
            seq: 5,
            bytes: b"cd".to_vec(),
        })
        .unwrap();
        // Non-Output between contiguous Output chunks prevents coalescing across it.
        q.try_send(FromHolder::PipeEnded).unwrap();
        q.try_send(FromHolder::Output {
            seq: 7,
            bytes: b"ef".to_vec(),
        })
        .unwrap();
        q.close_drain();

        assert!(matches!(
            q.recv(),
            RecvOutcome::Msg(FromHolder::Output { seq: 0, ref bytes }) if bytes == b"ab"
        ));
        assert!(matches!(
            q.recv(),
            RecvOutcome::Msg(FromHolder::Output { seq: 5, ref bytes }) if bytes == b"cd"
        ));
        assert!(matches!(q.recv(), RecvOutcome::Msg(FromHolder::PipeEnded)));
        assert!(matches!(
            q.recv(),
            RecvOutcome::Msg(FromHolder::Output { seq: 7, ref bytes }) if bytes == b"ef"
        ));
        assert!(matches!(q.recv(), RecvOutcome::Done { hang_up: false }));

        // 3. Frame bound (CONN_QUEUE) triggers Full when frames cannot coalesce.
        let q = WriteQueue::default();
        for _ in 0..CONN_QUEUE {
            q.try_send(FromHolder::PipeEnded).unwrap();
        }
        assert_eq!(q.try_send(FromHolder::PipeEnded), Err(EnqueueError::Full));
        // close_abort drops remaining frames immediately and rejects new sends.
        q.close_abort();
        assert!(matches!(q.recv(), RecvOutcome::Done { hang_up: false }));
        assert_eq!(q.try_send(FromHolder::PipeEnded), Err(EnqueueError::Closed));

        // 4. Byte bound (CONN_QUEUE_BYTES) triggers Full even for contiguous Output.
        let q = WriteQueue::default();
        let piece = vec![b'z'; REPLAY_PIECE];
        let max_pieces = CONN_QUEUE_BYTES / REPLAY_PIECE;
        let mut seq = 0u64;
        for _ in 0..max_pieces {
            q.try_send(FromHolder::Output {
                seq,
                bytes: piece.clone(),
            })
            .unwrap();
            seq += piece.len() as u64;
        }
        assert_eq!(
            q.try_send(FromHolder::Output {
                seq,
                bytes: vec![b'z'; 1],
            }),
            Err(EnqueueError::Full)
        );
    }
}
