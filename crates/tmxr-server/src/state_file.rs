//! Versioned server state file and live-holder adoption across restarts
//! (`docs/pane-holders.md`).
//!
//! Layout on disk inside the server's private state directory
//! (`<XDG_STATE_HOME>/tmxr/servers/<slug>-<hash>/`):
//! - `server.state`: 4-byte [`STATE_MAGIC`] (`b"TMXS"`), 2-byte little-endian
//!   [`STATE_VERSION`], followed by a `postcard`-encoded [`ServerState`] with
//!   no trailing bytes.
//! - `pane-<id>.snap`: optional [`Emulator::snapshot`] for each pane that was
//!   idle when state was saved.
//!
//! Before loading, [`take_state_file`] renames `server.state` to
//! `server.state.loading` so a corrupted or crashing state file is never
//! loaded twice.

use std::collections::{
    BTreeMap,
    BTreeSet,
    HashMap,
};
use std::io;
use std::path::{
    Path,
    PathBuf,
};
use std::sync::Arc;
use std::time::{
    Duration,
    Instant,
    SystemTime,
    UNIX_EPOCH,
};

use hjkl_layout::LayoutRect;
use serde::{
    Deserialize,
    Serialize,
};
use tmxr_config::{
    OwnOptions,
    OwnSessionOptions,
    SessionOptions,
    WindowOptions,
};
use tmxr_proto::socket::Endpoint;
use tmxr_term::Emulator;
use tracing::warn;

use crate::groups::SessionGroup;
use crate::hooks::HookTable;
use crate::layout::{
    self,
    PaneInfo,
};
use crate::model::{
    Environment,
    Pane,
    PaneId,
    Session,
    SessionId,
    Window,
    WindowId,
};
use crate::output::OutputHandle;
use crate::pane_io::{
    HolderClient,
    PaneIo,
    apply_modes_record,
};
use crate::server::{
    Buffer,
    Server,
};

/// Magic prefix of a versioned server state file.
pub const STATE_MAGIC: [u8; 4] = *b"TMXS";

/// Current server state file format version.
pub const STATE_VERSION: u16 = 1;

/// Maximum accepted state file size in bytes (64 MiB).
pub const MAX_STATE_BYTES: usize = 64 << 20;

/// File name of the active state file inside a server's state directory.
pub const STATE_FILE_NAME: &str = "server.state";

/// File name `server.state` is renamed to before loading.
pub const LOADING_FILE_NAME: &str = "server.state.loading";

/// Fixed header length: 4-byte magic + 2-byte version.
const HEADER_LEN: usize = 4 + 2;

/// Serialised server model written to `server.state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerState {
    pub instance_id: u64,
    pub holder_token: [u8; 16],
    pub next_pane: PaneId,
    pub next_window: WindowId,
    pub next_session: SessionId,
    pub next_spawn: u64,
    pub next_buffer: u32,
    pub next_pipe: u64,
    pub global_env: Vec<SavedEnvEntry>,
    pub global_hooks: HookTable,
    pub global_user_options: BTreeMap<String, String>,
    pub global_window_user_options: BTreeMap<String, String>,
    pub sessions: Vec<SavedSession>,
    pub groups: Vec<SavedSessionGroup>,
    pub windows: Vec<SavedWindow>,
    pub panes: Vec<SavedPane>,
    pub marked: Option<PaneId>,
    pub buffers: Vec<SavedBuffer>,
}

/// One entry in a global or session [`Environment`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedEnvEntry {
    pub name: String,
    pub value: Option<String>,
    pub hidden: bool,
}

/// An option override value in a session, window, or pane options table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedOptionValue {
    Scalar(String),
    Array(BTreeMap<u32, String>),
}

/// Serialised [`Session`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    pub id: SessionId,
    pub name: String,
    pub windows: BTreeMap<u32, WindowId>,
    pub current: u32,
    pub stack: Vec<u32>,
    pub cwd: PathBuf,
    pub env: Vec<SavedEnvEntry>,
    pub user_options: BTreeMap<String, String>,
    pub options: BTreeMap<String, SavedOptionValue>,
    pub hooks: HookTable,
    pub created_unix_secs: u64,
    pub activity_unix_secs: u64,
    pub last_attached_unix_secs: Option<u64>,
}

/// Serialised [`SessionGroup`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSessionGroup {
    pub name: String,
    pub sessions: Vec<SessionId>,
    pub windows: BTreeMap<u32, WindowId>,
}

/// Serialised [`Window`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub id: WindowId,
    pub name: String,
    pub layout: String,
    pub order: Vec<PaneId>,
    pub active: PaneId,
    pub last_panes: Vec<PaneId>,
    pub zoomed: bool,
    pub cols: u16,
    pub rows: u16,
    pub xpixel: u16,
    pub ypixel: u16,
    pub preset: usize,
    pub old_layout: Option<String>,
    pub bell: BTreeSet<SessionId>,
    pub activity: BTreeSet<SessionId>,
    pub silence: BTreeSet<SessionId>,
    pub user_options: BTreeMap<String, String>,
    pub options: BTreeMap<String, SavedOptionValue>,
    pub hooks: HookTable,
}

/// Serialised [`Pane`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    pub id: PaneId,
    pub window: WindowId,
    pub spawn_id: u64,
    pub argv: Vec<String>,
    pub start_cwd: PathBuf,
    pub title: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub dead: Option<Option<u32>>,
    pub dead_time_unix_secs: Option<u64>,
    pub dead_signal: Option<i32>,
    pub input_off: bool,
    pub empty: bool,
    pub holder_endpoint: Option<String>,
    pub snapshot_seq: Option<u64>,
    pub user_options: BTreeMap<String, String>,
    pub options: BTreeMap<String, SavedOptionValue>,
    pub hooks: HookTable,
}

/// Serialised paste [`Buffer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBuffer {
    pub name: String,
    pub data: String,
    pub automatic: bool,
    pub created_unix_secs: u64,
}

/// Filesystem-safe per-server directory key derived from `endpoint`'s slug and
/// a 64-bit FNV-1a hash of its full path (so two `-S` sockets with the same
/// basename never collide).
pub fn server_state_key(endpoint: &Endpoint) -> String {
    let hash = fnv1a_64(endpoint.path().as_os_str().as_encoded_bytes());
    format!("{}-{hash:016x}", endpoint.slug())
}

/// Private state directory for the server listening at `endpoint`.
pub fn state_dir_for(endpoint: &Endpoint) -> io::Result<PathBuf> {
    let base = hjkl_xdg::state_dir("tmxr").map_err(io::Error::other)?;
    Ok(base.join("servers").join(server_state_key(endpoint)))
}

/// Encode `state` with [`STATE_MAGIC`] + [`STATE_VERSION`] + `postcard` body.
pub fn encode_state_bytes(state: &ServerState) -> Result<Vec<u8>, String> {
    state.validate()?;
    let body = postcard::to_stdvec(state).map_err(|e| format!("state encode failed: {e}"))?;
    let total = HEADER_LEN + body.len();
    if total > MAX_STATE_BYTES {
        return Err(format!(
            "state size {total} exceeds limit {MAX_STATE_BYTES}"
        ));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&STATE_MAGIC);
    out.extend_from_slice(&STATE_VERSION.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Parse and structurally validate a serialised server state blob.
///
/// Enforces [`MAX_STATE_BYTES`], [`STATE_MAGIC`], [`STATE_VERSION`], exact
/// `postcard` decoding with no trailing bytes, and full referential/layout
/// integrity across sessions, groups, windows, panes, and counters.
pub fn load_state_bytes(bytes: &[u8]) -> Result<ServerState, String> {
    if bytes.len() > MAX_STATE_BYTES {
        return Err(format!(
            "state file of {} bytes exceeds limit of {MAX_STATE_BYTES}",
            bytes.len()
        ));
    }
    let rest = bytes
        .strip_prefix(&STATE_MAGIC)
        .ok_or_else(|| "bad state file magic".to_owned())?;
    let [lo, hi, body @ ..] = rest else {
        return Err("truncated state file header".to_owned());
    };
    let version = u16::from_le_bytes([*lo, *hi]);
    if version != STATE_VERSION {
        return Err(format!(
            "unsupported state file version {version} (expected {STATE_VERSION})"
        ));
    }
    let (state, trailing) = postcard::take_from_bytes::<ServerState>(body)
        .map_err(|e| format!("malformed state body: {e}"))?;
    if !trailing.is_empty() {
        return Err(format!(
            "trailing {} byte(s) after state body",
            trailing.len()
        ));
    }
    state.validate()?;
    Ok(state)
}

/// Rename `<state_dir>/server.state` to `<state_dir>/server.state.loading`
/// before reading so a corrupted or crashing state file is never loaded twice.
///
/// Returns `Ok(None)` if no `server.state` exists.
pub fn take_state_file(state_dir: &Path) -> io::Result<Option<PathBuf>> {
    let state_path = state_dir.join(STATE_FILE_NAME);
    let loading_path = state_dir.join(LOADING_FILE_NAME);
    match std::fs::rename(&state_path, &loading_path) {
        Ok(()) => Ok(Some(loading_path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // On Windows, `rename` fails if the destination already exists.
            std::fs::remove_file(&loading_path)?;
            match std::fs::rename(&state_path, &loading_path) {
                Ok(()) => Ok(Some(loading_path)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

impl ServerState {
    /// Verify all referential, counter, and layout invariants.
    pub fn validate(&self) -> Result<(), String> {
        let mut session_ids = BTreeSet::new();
        for s in &self.sessions {
            if !session_ids.insert(s.id) {
                return Err(format!("duplicate session id {}", s.id));
            }
            if s.id >= self.next_session {
                return Err(format!(
                    "session id {} >= next_session {}",
                    s.id, self.next_session
                ));
            }
        }

        let mut window_ids = BTreeSet::new();
        for w in &self.windows {
            if !window_ids.insert(w.id) {
                return Err(format!("duplicate window id {}", w.id));
            }
            if w.id >= self.next_window {
                return Err(format!(
                    "window id {} >= next_window {}",
                    w.id, self.next_window
                ));
            }
            if w.cols == 0 || w.rows == 0 {
                return Err(format!("window {} has zero dimension", w.id));
            }
        }

        let mut pane_window = HashMap::with_capacity(self.panes.len());
        for p in &self.panes {
            if pane_window.insert(p.id, p.window).is_some() {
                return Err(format!("duplicate pane id {}", p.id));
            }
            if p.id >= self.next_pane {
                return Err(format!("pane id {} >= next_pane {}", p.id, self.next_pane));
            }
            if p.spawn_id >= self.next_spawn {
                return Err(format!(
                    "pane {} spawn_id {} >= next_spawn {}",
                    p.id, p.spawn_id, self.next_spawn
                ));
            }
            if p.cols == 0 || p.rows == 0 {
                return Err(format!("pane {} has zero dimension", p.id));
            }
            if !window_ids.contains(&p.window) {
                return Err(format!(
                    "pane {} references missing window {}",
                    p.id, p.window
                ));
            }
        }

        let mut referenced_windows = BTreeSet::new();
        for s in &self.sessions {
            if s.windows.is_empty() {
                return Err(format!("session {} has no windows", s.id));
            }
            for &wid in s.windows.values() {
                if !window_ids.contains(&wid) {
                    return Err(format!(
                        "session {} references missing window {}",
                        s.id, wid
                    ));
                }
                referenced_windows.insert(wid);
            }
            if !s.windows.contains_key(&s.current) {
                return Err(format!(
                    "session {} current window index {} missing",
                    s.id, s.current
                ));
            }
            let mut seen_stack = BTreeSet::new();
            for &idx in &s.stack {
                if !s.windows.contains_key(&idx) || idx == s.current || !seen_stack.insert(idx) {
                    return Err(format!(
                        "session {} stack contains invalid or duplicate window index {idx}",
                        s.id
                    ));
                }
            }
        }
        if referenced_windows.len() != window_ids.len() {
            return Err("state contains window(s) not referenced by any session".to_owned());
        }

        for g in &self.groups {
            for &sid in &g.sessions {
                if !session_ids.contains(&sid) {
                    return Err(format!(
                        "session group {:?} references missing session {sid}",
                        g.name
                    ));
                }
            }
            for &wid in g.windows.values() {
                if !window_ids.contains(&wid) {
                    return Err(format!(
                        "session group {:?} references missing window {wid}",
                        g.name
                    ));
                }
            }
        }

        let mut claimed_panes = BTreeSet::new();
        for w in &self.windows {
            let (tree, _) = layout::parse(&w.layout)
                .map_err(|e| format!("window {} invalid layout: {e}", w.id))?;
            if let Some(ref old) = w.old_layout {
                layout::parse(old)
                    .map_err(|e| format!("window {} invalid old_layout: {e}", w.id))?;
            }
            let mut leaves = BTreeSet::new();
            for leaf in tree.leaves() {
                let pid = PaneId::try_from(leaf)
                    .map_err(|_| format!("window {} layout leaf {leaf} overflows PaneId", w.id))?;
                if !leaves.insert(pid) {
                    return Err(format!("window {} layout has duplicate pane {pid}", w.id));
                }
                let Some(&owner_wid) = pane_window.get(&pid) else {
                    return Err(format!(
                        "window {} layout references missing pane {pid}",
                        w.id
                    ));
                };
                if owner_wid != w.id {
                    return Err(format!(
                        "window {} layout contains pane {pid} belonging to window {owner_wid}",
                        w.id
                    ));
                }
                if !claimed_panes.insert(pid) {
                    return Err(format!("pane {pid} claimed by multiple windows"));
                }
            }
            if !leaves.contains(&w.active) {
                return Err(format!(
                    "window {} active pane {} not in layout",
                    w.id, w.active
                ));
            }
            let mut seen_last = BTreeSet::new();
            for &pid in &w.last_panes {
                if !leaves.contains(&pid) || pid == w.active || !seen_last.insert(pid) {
                    return Err(format!(
                        "window {} last_panes contains invalid or duplicate pane {pid}",
                        w.id
                    ));
                }
            }
            let mut seen_order = BTreeSet::new();
            for &pid in &w.order {
                if !leaves.contains(&pid) || !seen_order.insert(pid) {
                    return Err(format!(
                        "window {} order contains invalid or duplicate pane {pid}",
                        w.id
                    ));
                }
            }
            for &sid in w
                .bell
                .iter()
                .chain(w.activity.iter())
                .chain(w.silence.iter())
            {
                if !session_ids.contains(&sid) {
                    return Err(format!(
                        "window {} alert references missing session {sid}",
                        w.id
                    ));
                }
            }
        }

        if claimed_panes.len() != pane_window.len() {
            return Err("state contains pane(s) not present in any window layout".to_owned());
        }

        if let Some(marked) = self.marked
            && !pane_window.contains_key(&marked)
        {
            return Err(format!("marked pane {marked} does not exist"));
        }

        Ok(())
    }
}

impl Server {
    /// Capture the current server model into a [`ServerState`], using
    /// `snap_seqs` for panes whose emulator snapshots were saved.
    pub fn capture_state(&self, snap_seqs: &BTreeMap<PaneId, u64>) -> ServerState {
        let sessions = self
            .sessions
            .values()
            .map(|s| SavedSession {
                id: s.id,
                name: s.name.clone(),
                windows: s.windows.clone(),
                current: s.current,
                stack: s.stack.clone(),
                cwd: s.cwd.clone(),
                env: save_env(&s.env),
                user_options: s
                    .options
                    .user()
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect(),
                options: save_own_session_options(&s.options),
                hooks: s.hooks.clone(),
                created_unix_secs: to_unix_secs(s.created),
                activity_unix_secs: to_unix_secs(s.activity),
                last_attached_unix_secs: s.last_attached.map(to_unix_secs),
            })
            .collect();

        let groups = self
            .groups
            .iter()
            .map(|g| SavedSessionGroup {
                name: g.name.clone(),
                sessions: g.sessions.clone(),
                windows: g.windows().clone(),
            })
            .collect();

        let windows = self
            .windows
            .values()
            .map(|w| {
                let info = |pid: PaneId| PaneInfo {
                    active: w.active == pid,
                    last: w.last_panes.iter().position(|&p| p == pid),
                    index: w
                        .panes()
                        .iter()
                        .position(|&p| p == pid)
                        .and_then(|i| u32::try_from(i).ok())
                        .unwrap_or(0),
                };
                let dumped = layout::dump(&w.layout, w.cols.max(1), w.rows.max(1), &info);
                let old_layout = w
                    .old_layout
                    .as_ref()
                    .map(|old| layout::dump(old, w.cols.max(1), w.rows.max(1), &info));
                SavedWindow {
                    id: w.id,
                    name: w.name.clone(),
                    layout: dumped,
                    order: w.order.clone(),
                    active: w.active,
                    last_panes: w.last_panes.clone(),
                    zoomed: w.zoomed,
                    cols: w.cols.max(1),
                    rows: w.rows.max(1),
                    xpixel: w.xpixel,
                    ypixel: w.ypixel,
                    preset: w.preset,
                    old_layout,
                    bell: w.bell.clone(),
                    activity: w.activity.clone(),
                    silence: w.silence.clone(),
                    user_options: w
                        .options
                        .user()
                        .map(|(k, v)| (k.to_owned(), v.to_owned()))
                        .collect(),
                    options: save_own_options(&w.options),
                    hooks: w.hooks.clone(),
                }
            })
            .collect();

        let panes = self
            .panes
            .values()
            .map(|p| {
                let (rows, cols) = tmxr_term::screen_size(p.emu.screen());
                SavedPane {
                    id: p.id,
                    window: p.window,
                    spawn_id: p.spawn,
                    argv: p.argv.clone(),
                    start_cwd: p.start_cwd.clone(),
                    title: p.emu.title().map(str::to_owned),
                    cols: cols.max(1),
                    rows: rows.max(1),
                    dead: p.dead,
                    dead_time_unix_secs: p.dead_time.map(to_unix_secs),
                    dead_signal: p.dead_signal,
                    input_off: p.input_off,
                    empty: p.pty.is_empty() && p.dead.is_none(),
                    holder_endpoint: p
                        .pty
                        .holder_endpoint()
                        .map(|ep| ep.path().to_string_lossy().into_owned()),
                    snapshot_seq: snap_seqs.get(&p.id).copied(),
                    user_options: p
                        .options
                        .user()
                        .map(|(k, v)| (k.to_owned(), v.to_owned()))
                        .collect(),
                    options: save_own_options(&p.options),
                    hooks: p.hooks.clone(),
                }
            })
            .collect();

        let buffers = self
            .buffers
            .iter()
            .map(|b| SavedBuffer {
                name: b.name.clone(),
                data: b.data.clone(),
                automatic: b.automatic,
                created_unix_secs: to_unix_secs(b.created),
            })
            .collect();

        ServerState {
            instance_id: self.instance_id,
            holder_token: self.holder_token,
            next_pane: self.next_pane,
            next_window: self.next_window,
            next_session: self.next_session,
            next_spawn: self.next_spawn,
            next_buffer: self.next_buffer,
            next_pipe: self.next_pipe,
            global_env: save_env(&self.global_env),
            global_hooks: self.hooks.clone(),
            global_user_options: self.cfg.options.clone(),
            global_window_user_options: self.cfg.window_user.clone(),
            sessions,
            groups,
            windows,
            panes,
            marked: self.marked_pane(),
            buffers,
        }
    }

    /// Save idle pane emulator snapshots (`pane-<id>.snap`) and atomically
    /// write `server.state` into `state_dir`.
    pub fn save_state(&self, state_dir: &Path) -> io::Result<PathBuf> {
        ensure_private_state_dir(state_dir)?;

        let mut snap_seqs = BTreeMap::new();
        for (&pid, pane) in &self.panes {
            let snap_path = state_dir.join(pane_snap_name(pid));
            if pane.emu.is_idle()
                && let Ok(snap_bytes) = pane.emu.snapshot()
            {
                write_atomic_private(&snap_path, &snap_bytes)?;
                if let Some(seq) = pane.pty.consumed_seq() {
                    snap_seqs.insert(pid, seq);
                }
            } else {
                // Remove any stale snapshot from an earlier save so an
                // unreachable holder cannot later load outdated screen state.
                let _ = std::fs::remove_file(&snap_path);
            }
        }

        let state = self.capture_state(&snap_seqs);
        let bytes = encode_state_bytes(&state)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let state_path = state_dir.join(STATE_FILE_NAME);
        write_atomic_private(&state_path, &bytes)?;
        Ok(state_path)
    }

    /// Persist `server.state` (without emulator snapshots) whenever structural
    /// server state changed while `pane-holders` is enabled, so an abrupt
    /// server death (`SIGKILL` / crash) can be adopted by the next server from
    /// the holders' output rings.
    ///
    /// Hot-path events (normal PTY output, keystrokes, replay, format jobs,
    /// timer ticks) leave `live_state_dirty` clear so this does zero
    /// serialization and zero disk I/O. Pure `activity_unix_secs` ticks
    /// without any structural change also skip rewriting the file.
    pub fn sync_live_state(&mut self) {
        if !self.cfg.pane_holders || self.upgrading || self.exiting {
            return;
        }
        if self.sessions.is_empty() {
            if self.last_state_bytes.is_some() {
                self.clear_live_state();
            }
            self.live_state_dirty = false;
            return;
        }
        if !self.live_state_dirty {
            return;
        }
        self.live_state_dirty = false;
        let state = self.capture_state(&BTreeMap::new());
        let mut normalized = state.clone();
        for s in &mut normalized.sessions {
            s.activity_unix_secs = 0;
        }
        let Ok(cmp_bytes) = encode_state_bytes(&normalized) else {
            return;
        };
        if self.last_state_bytes.as_deref() == Some(cmp_bytes.as_slice()) {
            return;
        }
        let Ok(bytes) = encode_state_bytes(&state) else {
            return;
        };
        let Ok(state_dir) = state_dir_for(&self.endpoint) else {
            return;
        };
        if ensure_private_state_dir(&state_dir).is_ok()
            && write_atomic_private(&state_dir.join(STATE_FILE_NAME), &bytes).is_ok()
        {
            self.last_state_bytes = Some(cmp_bytes);
        }
    }

    /// Remove `server.state` on a clean non-upgrading shutdown so the next
    /// server start does not attempt to adopt closed panes.
    pub fn clear_live_state(&mut self) {
        if self.upgrading {
            return;
        }
        self.last_state_bytes = None;
        if let Ok(state_dir) = state_dir_for(&self.endpoint) {
            let _ = std::fs::remove_file(state_dir.join(STATE_FILE_NAME));
        }
    }

    /// Rename aside and adopt `server.state` from `state_dir`, reconnecting to
    /// any live pane holders.
    ///
    /// Returns `Ok(false)` when no state file is present.
    pub fn adopt_state(&mut self, state_dir: &Path) -> io::Result<bool> {
        let Some(loading_path) = take_state_file(state_dir)? else {
            return Ok(false);
        };
        let bytes = read_state_file_bounded(&loading_path)?;
        let state =
            load_state_bytes(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let now = Instant::now();
        self.instance_id = state.instance_id;
        self.holder_token = state.holder_token;
        self.next_pane = state.next_pane;
        self.next_window = state.next_window;
        self.next_session = state.next_session;
        self.next_spawn = state.next_spawn;
        self.next_buffer = state.next_buffer;
        self.next_pipe = state.next_pipe;
        self.global_env = restore_env(&state.global_env);
        self.hooks = state.global_hooks;
        self.cfg.options = state.global_user_options;
        self.cfg.window_user = state.global_window_user_options;
        self.marked = state.marked;

        self.buffers.clear();
        for b in state.buffers {
            self.buffers.push_back(Buffer {
                name: b.name,
                data: b.data,
                automatic: b.automatic,
                created: from_unix_secs(b.created_unix_secs),
            });
        }

        self.sessions.clear();
        for s in state.sessions {
            let options =
                restore_own_session_options(&s.options, &s.user_options, &self.cfg.session);
            self.sessions.insert(
                s.id,
                Session {
                    id: s.id,
                    name: s.name,
                    windows: s.windows,
                    current: s.current,
                    stack: s.stack,
                    cwd: s.cwd,
                    env: restore_env(&s.env),
                    hooks: s.hooks,
                    monitor_hooks: crate::hooks::MonitorTable::new(),
                    options,
                    created: from_unix_secs(s.created_unix_secs),
                    last_used: now,
                    activity: from_unix_secs(s.activity_unix_secs),
                    last_attached: s.last_attached_unix_secs.map(from_unix_secs),
                    key_at: None,
                    pasting: false,
                    seen: now,
                },
            );
        }
        self.had_session = !self.sessions.is_empty();

        self.groups = state
            .groups
            .into_iter()
            .map(|g| SessionGroup::new(g.name, g.sessions, g.windows))
            .collect();

        self.windows.clear();
        let mut pane_rects: HashMap<PaneId, LayoutRect> = HashMap::new();
        for w in state.windows {
            let (layout_tree, _) = layout::parse(&w.layout)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let old_layout = match w.old_layout {
                Some(ref old) => Some(
                    layout::parse(old)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
                        .0,
                ),
                None => None,
            };
            let options = restore_own_options(&w.options, &w.user_options, &self.cfg.window);
            let win = Window {
                id: w.id,
                name: w.name,
                layout: layout_tree,
                order: w.order,
                active: w.active,
                last_panes: w.last_panes,
                latest: None,
                zoomed: w.zoomed,
                bell: w.bell,
                cols: w.cols,
                rows: w.rows,
                xpixel: w.xpixel,
                ypixel: w.ypixel,
                preset: w.preset,
                old_layout,
                options,
                activity: w.activity,
                silence: w.silence,
                silence_raised: false,
                last_output: now,
                hooks: w.hooks,
                monitor_hooks: crate::hooks::MonitorTable::new(),
            };
            for (pid, rect) in win.visible_rects() {
                pane_rects.insert(pid, rect);
            }
            for (pid, rect) in layout::pane_rects(&win.layout, win.cols, win.rows) {
                pane_rects.entry(pid).or_insert(rect);
            }
            self.windows.insert(w.id, win);
        }

        let orphan_timeout_ms = self.holder_orphan_timeout_ms();
        let mut consumed_snaps = Vec::new();
        self.panes.clear();
        for p in state.panes {
            let snap_path = state_dir.join(pane_snap_name(p.id));
            let snap_emu = match std::fs::read(&snap_path) {
                Ok(snap_bytes) => {
                    consumed_snaps.push(snap_path);
                    Emulator::from_snapshot(&snap_bytes).ok()
                }
                Err(_) => None,
            };

            let history_limit = self
                .session_of_window(p.window)
                .map_or(self.cfg.session.history_limit, |sid| {
                    self.session_options(sid).history_limit
                });
            let rect = pane_rects
                .get(&p.id)
                .copied()
                .unwrap_or_else(|| LayoutRect::new(0, 0, p.cols, p.rows));
            let cell_pixels = self
                .windows
                .get(&p.window)
                .map_or((0, 0), |w| (w.xpixel, w.ypixel));
            let pane_options = restore_own_options(&p.options, &p.user_options, &self.cfg.window);

            let (pty, output, mut emu, dead, dead_time, dead_signal, holder_piping) =
                if let Some(ref ep_str) = p.holder_endpoint
                    && p.dead.is_none()
                {
                    let holder_ep = Endpoint::resolve(Some(Path::new(ep_str)), None);
                    let output = OutputHandle::default();
                    let from_seq = snap_emu.as_ref().and(p.snapshot_seq);
                    match holder_ep.map_err(|e| e.to_string()).and_then(|ep| {
                        HolderClient::connect_existing(
                            &ep,
                            self.holder_token,
                            p.id,
                            p.spawn_id,
                            from_seq,
                            orphan_timeout_ms,
                            Arc::clone(&output.0),
                            self.events.clone(),
                        )
                    }) {
                        Ok(adopted) => {
                            let mut emu = match (snap_emu, adopted.needs_fresh_emulator) {
                                (Some(mut emu), false) => {
                                    let (r, c) = tmxr_term::screen_size(emu.screen());
                                    if r != p.rows || c != p.cols {
                                        emu.resize(p.rows.max(1), p.cols.max(1));
                                    }
                                    emu
                                }
                                _ => {
                                    let mut emu = self.new_emulator(
                                        p.rows.max(1),
                                        p.cols.max(1),
                                        history_limit,
                                    );
                                    if let Some((_, ref modes)) = adopted.modes {
                                        let effective =
                                            pane_options.over(self.window_options(p.window));
                                        apply_modes_record(
                                            &mut emu,
                                            modes,
                                            effective.alternate_screen,
                                            self.extended_keys(),
                                            self.cfg.kitty_keys,
                                        );
                                    }
                                    if let Some(ref title) = p.title {
                                        emu.set_title(title.clone());
                                    }
                                    emu
                                }
                            };
                            emu.set_passthrough_supported(adopted.client.bundled_conpty());
                            let holder_piping = adopted.client.initial_piping();
                            (
                                PaneIo::Holder(adopted.client),
                                output,
                                emu,
                                None,
                                None,
                                None,
                                holder_piping,
                            )
                        }
                        Err(e) => {
                            warn!(pane = p.id, "could not adopt pane holder: {e}");
                            let emu = snap_emu.unwrap_or_else(|| {
                                let mut emu =
                                    self.new_emulator(p.rows.max(1), p.cols.max(1), history_limit);
                                if let Some(ref title) = p.title {
                                    emu.set_title(title.clone());
                                }
                                emu
                            });
                            (
                                PaneIo::empty(),
                                OutputHandle::default(),
                                emu,
                                Some(None),
                                Some(SystemTime::now()),
                                None,
                                false,
                            )
                        }
                    }
                } else {
                    let emu = snap_emu.unwrap_or_else(|| {
                        let mut emu =
                            self.new_emulator(p.rows.max(1), p.cols.max(1), history_limit);
                        if let Some(ref title) = p.title {
                            emu.set_title(title.clone());
                        }
                        emu
                    });
                    let dead = if p.empty { None } else { p.dead.or(Some(None)) };
                    let dead_time = p
                        .dead_time_unix_secs
                        .map(from_unix_secs)
                        .or_else(|| dead.map(|_| SystemTime::now()));
                    (
                        PaneIo::empty(),
                        OutputHandle::default(),
                        emu,
                        dead,
                        dead_time,
                        p.dead_signal,
                        false,
                    )
                };

            emu.set_cell_pixel_size(cell_pixels.0, cell_pixels.1);
            self.panes.insert(
                p.id,
                Pane {
                    id: p.id,
                    window: p.window,
                    pty,
                    emu,
                    rect,
                    start_cwd: p.start_cwd,
                    copy: None,
                    saved_copy: None,
                    last_search: None,
                    spawn: p.spawn_id,
                    argv: p.argv,
                    dead,
                    dead_time,
                    dead_signal,
                    dead_line_at: None,
                    clock: false,
                    view: None,
                    input_off: p.input_off,
                    focused: false,
                    output,
                    pipe: None,
                    holder_piping,
                    hooks: p.hooks,
                    monitor_hooks: crate::hooks::MonitorTable::new(),
                    options: pane_options,
                    scrollbar_shown_until: None,
                },
            );
        }

        self.apply_kitty_keys();
        self.watched = crate::notify::Watched::of(self);

        let _ = std::fs::remove_file(&loading_path);
        for snap in consumed_snaps {
            let _ = std::fs::remove_file(snap);
        }
        if !self.sessions.is_empty() {
            self.live_state_dirty = true;
        }

        Ok(true)
    }
}

fn pane_snap_name(pid: PaneId) -> String {
    format!("pane-{pid}.snap")
}

fn to_unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn from_unix_secs(secs: u64) -> SystemTime {
    UNIX_EPOCH
        .checked_add(Duration::from_secs(secs))
        .unwrap_or(UNIX_EPOCH)
}

fn read_state_file_bounded(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)?;
    let limit = (MAX_STATE_BYTES as u64).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("state file exceeds limit of {MAX_STATE_BYTES} bytes"),
        ));
    }
    Ok(bytes)
}

fn save_env(env: &Environment) -> Vec<SavedEnvEntry> {
    let mut out: Vec<SavedEnvEntry> = env
        .iter()
        .map(|(k, v)| SavedEnvEntry {
            name: k.to_owned(),
            value: v.map(str::to_owned),
            hidden: false,
        })
        .collect();
    out.extend(env.hidden().map(|(k, v)| SavedEnvEntry {
        name: k.to_owned(),
        value: v.map(str::to_owned),
        hidden: true,
    }));
    out
}

fn restore_env(entries: &[SavedEnvEntry]) -> Environment {
    let mut env = Environment::default();
    for entry in entries {
        if entry.hidden
            && let Some(ref val) = entry.value
        {
            env.set_hidden(&entry.name, val.clone());
        } else {
            env.set(&entry.name, entry.value.clone());
        }
    }
    env
}

fn save_own_session_options(own: &OwnSessionOptions) -> BTreeMap<String, SavedOptionValue> {
    let mut out = BTreeMap::new();
    for &name in SessionOptions::NAMES {
        if let Some(items) = own.items(name) {
            out.insert(name.to_owned(), SavedOptionValue::Array(items.clone()));
        } else if let Some(val) = own.show(name) {
            out.insert(name.to_owned(), SavedOptionValue::Scalar(val));
        }
    }
    out
}

fn restore_own_session_options(
    saved: &BTreeMap<String, SavedOptionValue>,
    user: &BTreeMap<String, String>,
    inherited: &SessionOptions,
) -> OwnSessionOptions {
    let mut own = OwnSessionOptions::default();
    for (name, val) in saved {
        match val {
            SavedOptionValue::Scalar(v) => {
                let _ = own.set(name, Some(v), false, inherited);
            }
            SavedOptionValue::Array(items) => {
                if items.is_empty() {
                    let _ = own.set(name, Some(""), false, inherited);
                } else {
                    for (&idx, item) in items {
                        let _ = own.set_item(name, idx, item, false, inherited);
                    }
                }
            }
        }
    }
    for (k, v) in user {
        let _ = own.set(k, Some(v), false, inherited);
    }
    own
}

fn save_own_options(own: &OwnOptions) -> BTreeMap<String, SavedOptionValue> {
    let mut out = BTreeMap::new();
    for &name in WindowOptions::NAMES {
        if let Some(items) = own.items(name) {
            out.insert(name.to_owned(), SavedOptionValue::Array(items.clone()));
        } else if let Some(val) = own.show(name) {
            out.insert(name.to_owned(), SavedOptionValue::Scalar(val));
        }
    }
    out
}

fn restore_own_options(
    saved: &BTreeMap<String, SavedOptionValue>,
    user: &BTreeMap<String, String>,
    inherited: &WindowOptions,
) -> OwnOptions {
    let mut own = OwnOptions::default();
    for (name, val) in saved {
        match val {
            SavedOptionValue::Scalar(v) => {
                let _ = own.set(name, Some(v), false, inherited);
            }
            SavedOptionValue::Array(items) => {
                if items.is_empty() {
                    let _ = own.set(name, Some(""), false, inherited);
                } else {
                    for (&idx, item) in items {
                        let _ = own.set_item(name, idx, item, false, inherited);
                    }
                }
            }
        }
    }
    for (k, v) in user {
        let _ = own.set(k, Some(v), false, inherited);
    }
    own
}

fn ensure_private_state_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{
            DirBuilderExt as _,
            PermissionsExt as _,
        };
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let write_res = (|| -> io::Result<()> {
        let mut file = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(path)?;
            std::fs::rename(&tmp, path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// 64-bit FNV-1a hash, deterministic across platforms and Rust releases.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    mod fixture;
    mod golden;
    mod spellings;

    use super::*;
    use hjkl_layout::LayoutTree;
    use std::sync::mpsc;

    fn test_server() -> Server {
        let (tx, _rx) = mpsc::channel();
        let ep = Endpoint::resolve(Some(Path::new("/tmp/tmxr-state-test")), None).unwrap();
        let mut srv = Server::new(ep, tmxr_config::defaults(), None, tx);
        srv.instance_id = 0x1234_5678_9abc_def0;
        srv.holder_token = [0x42; 16];
        srv.next_session = 3;
        srv.next_window = 5;
        srv.next_pane = 7;
        srv.next_spawn = 9;
        srv.next_buffer = 2;
        srv.next_pipe = 4;

        let mut env = Environment::default();
        env.set("FOO", Some("bar".into()));
        env.set("REMOVED", None);
        env.set_hidden("SECRET", "shh".into());

        let mut sess_opts = OwnSessionOptions::default();
        sess_opts
            .set("status-left", Some("[custom]"), false, &srv.cfg.session)
            .unwrap();
        sess_opts
            .set("@my_opt", Some("val"), false, &srv.cfg.session)
            .unwrap();

        let mut windows_map = BTreeMap::new();
        windows_map.insert(0, 2);
        srv.sessions.insert(
            1,
            Session {
                id: 1,
                name: "work".into(),
                windows: windows_map.clone(),
                current: 0,
                stack: Vec::new(),
                cwd: PathBuf::from("/tmp"),
                env,
                hooks: HookTable::from([("session-renamed".into(), vec!["display hi".into()])]),
                monitor_hooks: crate::hooks::MonitorTable::new(),
                options: sess_opts,
                created: from_unix_secs(1_700_000_000),
                last_used: Instant::now(),
                activity: from_unix_secs(1_700_000_100),
                last_attached: Some(from_unix_secs(1_700_000_200)),
                key_at: None,
                pasting: false,
                seen: Instant::now(),
            },
        );
        srv.groups
            .push(SessionGroup::new("grp".into(), vec![1], windows_map));

        let mut win_opts = OwnOptions::default();
        win_opts
            .set("automatic-rename", Some("off"), false, &srv.cfg.window)
            .unwrap();
        win_opts
            .set("@wopt", Some("wval"), false, &srv.cfg.window)
            .unwrap();
        srv.windows.insert(
            2,
            Window {
                id: 2,
                name: "editor".into(),
                layout: LayoutTree::Leaf(4),
                order: vec![4],
                active: 4,
                last_panes: Vec::new(),
                latest: None,
                zoomed: true,
                bell: BTreeSet::from([1]),
                cols: 100,
                rows: 30,
                xpixel: 8,
                ypixel: 16,
                preset: 1,
                old_layout: None,
                options: win_opts,
                activity: BTreeSet::new(),
                silence: BTreeSet::new(),
                silence_raised: false,
                last_output: Instant::now(),
                hooks: HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
            },
        );

        let mut emu = Emulator::new(30, 100, 1000);
        drop(emu.process(b"hello state world"));
        emu.set_title("my-pane".into());

        let mut pane_opts = OwnOptions::default();
        pane_opts
            .set("@popt", Some("pval"), false, &srv.cfg.window)
            .unwrap();
        srv.panes.insert(
            4,
            Pane {
                id: 4,
                window: 2,
                pty: PaneIo::empty(),
                emu,
                rect: LayoutRect::new(0, 0, 100, 30),
                start_cwd: PathBuf::from("/tmp"),
                copy: None,
                saved_copy: None,
                last_search: None,
                spawn: 6,
                argv: vec!["/bin/sh".into()],
                dead: None,
                dead_time: None,
                dead_signal: None,
                dead_line_at: None,
                clock: false,
                view: None,
                input_off: true,
                focused: false,
                output: OutputHandle::default(),
                pipe: None,
                holder_piping: false,
                hooks: HookTable::new(),
                monitor_hooks: crate::hooks::MonitorTable::new(),
                options: pane_opts,
                scrollbar_shown_until: None,
            },
        );
        srv.marked = Some(4);
        srv.buffers.push_back(Buffer {
            name: "buffer0".into(),
            data: "copied text".into(),
            automatic: true,
            created: from_unix_secs(1_700_000_300),
        });
        srv
    }

    #[test]
    fn round_trip_save_and_load() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = test_server();
        let path = srv.save_state(tmp.path()).unwrap();
        assert!(path.is_file());
        assert!(tmp.path().join("pane-4.snap").is_file());

        let bytes = std::fs::read(&path).unwrap();
        let loaded = load_state_bytes(&bytes).unwrap();
        assert_eq!(loaded.instance_id, 0x1234_5678_9abc_def0);
        assert_eq!(loaded.holder_token, [0x42; 16]);
        assert_eq!(loaded.next_session, 3);
        assert_eq!(loaded.next_window, 5);
        assert_eq!(loaded.next_pane, 7);
        assert_eq!(loaded.next_spawn, 9);
        assert_eq!(loaded.marked, Some(4));
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].data, "copied text");
        assert_eq!(loaded.sessions.len(), 1);
        assert_eq!(loaded.sessions[0].name, "work");
        assert_eq!(loaded.groups.len(), 1);
        assert_eq!(loaded.windows.len(), 1);
        assert!(loaded.windows[0].zoomed);
        assert_eq!(loaded.panes.len(), 1);
        assert_eq!(loaded.panes[0].title.as_deref(), Some("my-pane"));
        assert!(loaded.panes[0].input_off);

        // Adopt into a fresh server and verify IDs, options, screen, and cleanup.
        let (tx, _rx) = mpsc::channel();
        let ep = Endpoint::resolve(Some(Path::new("/tmp/tmxr-state-test")), None).unwrap();
        let mut srv2 = Server::new(ep, tmxr_config::defaults(), None, tx);
        assert!(srv2.adopt_state(tmp.path()).unwrap());
        assert_eq!(srv2.instance_id, 0x1234_5678_9abc_def0);
        assert_eq!(srv2.holder_token, [0x42; 16]);
        assert_eq!(srv2.next_pane, 7);
        assert_eq!(srv2.marked, Some(4));
        assert_eq!(srv2.sessions[&1].name, "work");
        assert_eq!(
            srv2.sessions[&1].options.show("@my_opt").as_deref(),
            Some("val")
        );
        assert_eq!(srv2.sessions[&1].env.lookup("FOO"), Some(Some("bar")));
        assert_eq!(srv2.sessions[&1].env.lookup("REMOVED"), Some(None));
        assert_eq!(srv2.sessions[&1].env.lookup("SECRET"), Some(Some("shh")));
        assert_eq!(srv2.windows[&2].name, "editor");
        assert!(srv2.windows[&2].zoomed);
        assert_eq!(
            srv2.windows[&2].options.show("@wopt").as_deref(),
            Some("wval")
        );
        assert!(
            srv2.panes[&4]
                .emu
                .screen()
                .contents()
                .contains("hello state world")
        );
        assert_eq!(
            srv2.panes[&4].options.show("@popt").as_deref(),
            Some("pval")
        );
        assert_eq!(srv2.buffers.len(), 1);

        // State file and snapshot were removed after successful adoption.
        assert!(!tmp.path().join(STATE_FILE_NAME).exists());
        assert!(!tmp.path().join(LOADING_FILE_NAME).exists());
        assert!(!tmp.path().join("pane-4.snap").exists());
        assert!(!srv2.adopt_state(tmp.path()).unwrap());
    }

    #[test]
    fn take_state_file_renames_aside_so_bad_file_is_not_loaded_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join(STATE_FILE_NAME);
        std::fs::write(&state_path, b"corrupt").unwrap();

        let taken = take_state_file(tmp.path()).unwrap().unwrap();
        assert_eq!(taken, tmp.path().join(LOADING_FILE_NAME));
        assert!(!state_path.exists());
        assert!(taken.is_file());

        // Second call sees no state file.
        assert_eq!(take_state_file(tmp.path()).unwrap(), None);
    }

    #[test]
    fn rejects_bad_magic_version_trailing_and_dangling_ids() {
        let srv = test_server();
        let state = srv.capture_state(&BTreeMap::new());
        let valid = encode_state_bytes(&state).unwrap();
        assert!(load_state_bytes(&valid).is_ok());

        // Bad magic
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(load_state_bytes(&bad_magic).is_err());

        // Bad version
        let mut bad_ver = valid.clone();
        bad_ver[4..6].copy_from_slice(&99u16.to_le_bytes());
        assert!(load_state_bytes(&bad_ver).is_err());

        // Trailing bytes
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(load_state_bytes(&trailing).is_err());

        // Dangling marked pane
        let mut dangling = state.clone();
        dangling.marked = Some(999);
        assert!(dangling.validate().is_err());

        // Dangling session -> window
        let mut dangling_win = state.clone();
        dangling_win.sessions[0].windows.insert(1, 999);
        assert!(dangling_win.validate().is_err());

        // Dangling window -> active pane
        let mut dangling_pane = state.clone();
        dangling_pane.windows[0].active = 999;
        assert!(dangling_pane.validate().is_err());

        // Bad layout string
        let mut bad_layout = state.clone();
        bad_layout.windows[0].layout = "not-a-layout".into();
        assert!(bad_layout.validate().is_err());

        // Duplicate entries in order
        let mut dup_order = state.clone();
        dup_order.windows[0].order = vec![4, 4];
        assert!(dup_order.validate().is_err());

        // Orphan window not referenced by any session
        let mut orphan_win = state;
        orphan_win.sessions.clear();
        orphan_win.groups.clear();
        orphan_win.windows[0].bell.clear();
        assert!(orphan_win.validate().is_err());

        // Extreme timestamp does not panic
        assert_eq!(from_unix_secs(u64::MAX), UNIX_EPOCH);
    }

    #[test]
    fn adopt_state_marks_unreachable_holder_pane_dead_with_saved_screen() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = test_server();
        let mut state = srv.capture_state(&BTreeMap::new());
        state.panes[0].holder_endpoint = Some(
            tmp.path()
                .join("nonexistent-holder.sock")
                .display()
                .to_string(),
        );
        state.panes[0].empty = false;
        let bytes = encode_state_bytes(&state).unwrap();
        std::fs::write(tmp.path().join(STATE_FILE_NAME), bytes).unwrap();
        // Write a snapshot for pane 4 so the dead pane keeps its saved screen.
        let snap = srv.panes[&4].emu.snapshot().unwrap();
        std::fs::write(tmp.path().join("pane-4.snap"), snap).unwrap();

        let (tx, _rx) = mpsc::channel();
        let ep = Endpoint::resolve(Some(Path::new("/tmp/tmxr-state-test")), None).unwrap();
        let mut srv2 = Server::new(ep, tmxr_config::defaults(), None, tx);
        assert!(srv2.adopt_state(tmp.path()).unwrap());
        let p = &srv2.panes[&4];
        assert!(
            p.dead.is_some(),
            "unreachable holder must produce a dead pane"
        );
        assert!(p.emu.screen().contents().contains("hello state world"));
    }
}
