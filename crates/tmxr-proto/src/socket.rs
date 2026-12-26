//! Where a server listens and who may open it.
//!
//! - Unix: a socket file named after the label inside a per-user directory
//!   `<base>/tmxr-<uid>`, where `<base>` is `$TMXR_TMPDIR`, `$TMPDIR` or
//!   `/tmp` (first set wins, [`socket_base`]). The directory is created `0700` and
//!   refused unless it is a real directory owned by us with no group/other
//!   access. A `-S` socket's directory is the user's choice, as in tmux.
//! - Windows: the named pipe `\\.\pipe\tmxr-<user>-<label>`, created with a
//!   DACL that grants access to its owner and SYSTEM.
//!
//! [`Access::Users`] opens the socket file or pipe to every local user; the
//! server then admits only the users `server-access` names, by checking each
//! connection's user.
//!
//! A client checks the server too ([`Endpoint::check_socket_dir`],
//! [`Endpoint::check_server`]).

use std::io;
use std::path::{
    Path,
    PathBuf,
};

use interprocess::local_socket::traits::Stream as _;
use interprocess::local_socket::{
    GenericFilePath,
    Listener,
    ListenerOptions,
    Stream,
    ToFsName,
};

/// Environment variable set in every pane:
/// `<endpoint>,<server pid>:<instance id>,<session id>` (or legacy
/// `<endpoint>,<server pid>,<session id>`).
pub const ENV_TMXR: &str = "TMXR";
/// Environment variable set in every pane: `%<pane id>`.
pub const ENV_TMXR_PANE: &str = "TMXR_PANE";
/// Label used when neither `-L` nor `-S` is given.
pub const DEFAULT_LABEL: &str = "default";

/// Who may open the endpoint (`socket-access`), fixed when it is bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The user running the server, and root or SYSTEM.
    Owner,
    /// Every local user: the socket file is `0666`, the pipe's DACL also
    /// grants authenticated users. The server checks who each one is.
    Users,
}

/// A server's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    path: PathBuf,
}

impl Endpoint {
    /// Pick the endpoint the way tmux does: `-S` path, then `-L` label, then
    /// the server named in `$TMXR` (so commands run inside a pane reach that
    /// pane's server), then the default label.
    pub fn resolve(socket: Option<&Path>, label: Option<&str>) -> io::Result<Self> {
        if let Some(path) = socket {
            return Ok(Self {
                path: path.to_path_buf(),
            });
        }
        if let Some(label) = label {
            return Self::for_label(label);
        }
        if let Some(path) = std::env::var_os(ENV_TMXR)
            .and_then(|v| v.into_string().ok())
            .and_then(|v| parse_tmxr_env(&v).map(|(p, _, _)| p))
        {
            return Ok(Self { path });
        }
        Self::for_label(DEFAULT_LABEL)
    }

    /// The endpoint for a `-L` label.
    pub fn for_label(label: &str) -> io::Result<Self> {
        validate_label(label)?;
        Ok(Self {
            path: label_path(label)?,
        })
    }

    /// The owner-only endpoint for a pane holder belonging to `server` and
    /// `pane_id`, regardless of `server`'s `socket-access` or `-S` path.
    ///
    /// Named from a 64-bit FNV-1a hash of `server`'s full path and `pane_id`:
    /// inside `<base>/tmxr-<uid>/` on Unix (so `sun_path` stays short and
    /// owner-only), and `\\.\pipe\tmxr-h-<user_sid>-<hash16>-<pane_id>` on
    /// Windows (using the current process token's user SID, never `USERNAME`).
    pub fn holder(server: &Self, pane_id: u32) -> io::Result<Self> {
        let hash = fnv1a_64(server.path.as_os_str().as_encoded_bytes());
        #[cfg(unix)]
        {
            Ok(Self {
                path: private_dir().join(format!("h-{hash:016x}-{pane_id}")),
            })
        }
        #[cfg(windows)]
        {
            let sid = current_user()?;
            Ok(Self {
                path: PathBuf::from(format!(r"\\.\pipe\tmxr-h-{sid}-{hash:016x}-{pane_id}")),
            })
        }
    }

    /// The socket path (a pipe path on Windows).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The socket's last path component with everything but ASCII letters,
    /// digits and `-` replaced by `_`: a name for per-server files (logs,
    /// resurrect saves) that is safe on every filesystem.
    pub fn slug(&self) -> String {
        let name = self
            .path
            .file_name()
            .map_or_else(|| DEFAULT_LABEL.into(), |n| n.to_string_lossy());
        name.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// Connect to a server at this endpoint.
    pub fn connect(&self) -> io::Result<Stream> {
        Stream::connect(self.name()?)
    }

    /// Stop new clients reaching an exiting server: on Unix the socket file
    /// goes, so a client that comes next finds no server and starts one,
    /// rather than connecting to this one as it closes. A Windows pipe ends
    /// with its listener; there is no name to take away first.
    pub fn release(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
        #[cfg(windows)]
        {
            Ok(())
        }
    }

    /// Show a running server's socket as in use to a cleaner of old files
    /// (systemd-tmpfiles ages `/tmp` by each file's newest timestamp): on
    /// Unix its mode is set again, which renews its ctime, as tmux's
    /// `server_update_socket` does. A Windows pipe has no file to age.
    pub fn refresh(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            let mode = std::fs::metadata(&self.path)?.permissions();
            std::fs::set_permissions(&self.path, mode)
        }
        #[cfg(windows)]
        {
            Ok(())
        }
    }

    /// Whether this socket lives in tmxr's own per-user directory (label and
    /// holder sockets), which other users cannot reach whatever the socket's
    /// own mode.
    pub fn in_private_dir(&self) -> bool {
        #[cfg(unix)]
        {
            self.path.parent() == Some(private_dir().as_path())
        }
        #[cfg(windows)]
        {
            false
        }
    }

    /// Whether this names one of this user's label sockets, however it was
    /// chosen (`-L`, `-S` or `$TMXR`) and whatever the base directory: a
    /// client takes only its own user's server there. Any other path is the
    /// caller's choice, and may be another user's server (`server-access`).
    fn is_own_label(&self) -> bool {
        #[cfg(unix)]
        {
            self.path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| *name == *private_dir_name().as_str())
        }
        #[cfg(windows)]
        {
            // Pipe names are not case-sensitive.
            let prefix = label_prefix();
            self.path
                .as_os_str()
                .as_encoded_bytes()
                .get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
        }
    }

    /// A client's check before it connects: on Unix, one of this user's label
    /// sockets must be in a directory as a server makes it, as tmux's client
    /// checks its own. Does nothing for any other path, or on Windows.
    ///
    /// # Errors
    ///
    /// `NotFound` for a directory that is not there (no server), and
    /// `PermissionDenied` for one that is not a directory (a symlink), is
    /// another user's, or is open to others.
    pub fn check_socket_dir(&self) -> io::Result<()> {
        #[cfg(unix)]
        if self.is_own_label()
            && let Some(dir) = self.path.parent()
        {
            check_private_dir(dir)?;
        }
        Ok(())
    }

    /// A client's check once connected, before it sends a byte. It asks
    /// about the connection, not the path.
    ///
    /// - At one of this user's label sockets the server runs as this user; on
    ///   Windows the pipe is this user's or an elevated process's too.
    /// - On Windows, the server of a pipe this user owns at any other path
    ///   runs as this user too.
    /// - Any other path is left to whoever chose it (`server-access`).
    ///
    /// # Errors
    ///
    /// `PermissionDenied`, naming the path, where the server is not one to
    /// talk to or that cannot be told.
    pub fn check_server(&self, stream: &Stream) -> io::Result<()> {
        let refused = |why: String| {
            let path = self.path.display();
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("refusing the server at {path}: {why}"),
            )
        };
        #[cfg(unix)]
        let checked = if self.is_own_label() {
            verify_peer_is_owner(stream)
        } else {
            Ok(())
        };
        #[cfg(windows)]
        let checked = current_user().and_then(|me| {
            let pipe = win_user::pipe_security(stream, &me)?;
            judge_pipe(self.is_own_label(), &me, &pipe, || peer_user(stream))
        });
        checked.map_err(|e| refused(format!("{e}; {ELSEWHERE}")))?;
        // A client's rule alone.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if self.is_own_label() {
            let uid = peer_uid(stream).map_err(|e| refused(e.to_string()))?;
            let read = |path| std::fs::read_to_string(path).unwrap_or_default();
            let overflow = read("/proc/sys/kernel/overflowuid");
            if !uid_names_the_peer(uid, &overflow, &read("/proc/self/uid_map")) {
                // `ELSEWHERE` would not help: any label socket reads the same.
                return Err(refused(format!(
                    "uid {uid} stands for every user this user namespace cannot name; \
                     use a -S path outside tmxr-{uid}"
                )));
            }
        }
        Ok(())
    }

    /// Bind a listener at this endpoint, open to `access`, replacing a stale
    /// socket file left by a server that died. Fails with `AddrInUse` if a
    /// live server owns it.
    pub fn listen(&self, access: Access) -> io::Result<Listener> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            if let Some(dir) = self.path.parent() {
                if self.in_private_dir() {
                    ensure_private_dir(dir)?;
                } else {
                    std::fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(dir)?;
                }
            }
            match self.bind(access) {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    if self.connect().is_ok() {
                        return Err(e);
                    }
                    std::fs::remove_file(&self.path)?;
                    self.bind(access)
                }
                other => other,
            }
        }
        #[cfg(windows)]
        {
            self.bind(access)
        }
    }

    #[cfg(unix)]
    fn bind(&self, access: Access) -> io::Result<Listener> {
        use std::os::unix::fs::PermissionsExt;
        if access == Access::Owner && !self.in_private_dir() {
            return self.bind_private();
        }
        let listener = ListenerOptions::new()
            .name(self.name()?)
            .reclaim_name(true)
            .create_sync()?;
        // Connecting needs write permission on the socket file.
        let mode = match access {
            Access::Owner => 0o600,
            Access::Users => 0o666,
        };
        std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(mode))?;
        Ok(listener)
    }

    /// Bind an owner-only socket outside the private directory without a
    /// window where the file exists under the process umask before `chmod`:
    /// bind inside a `0700` sibling directory, set `0600`, hard-link into
    /// place (failing with `AddrInUse` if the target already exists), and
    /// remove the temporary directory.
    #[cfg(unix)]
    fn bind_private(&self) -> io::Result<Listener> {
        use std::os::unix::fs::{
            DirBuilderExt as _,
            PermissionsExt as _,
        };
        use std::sync::atomic::{
            AtomicU64,
            Ordering,
        };

        static SEQ: AtomicU64 = AtomicU64::new(0);

        struct Cleanup {
            sock: PathBuf,
            dir: PathBuf,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.sock);
                let _ = std::fs::remove_dir(&self.dir);
            }
        }

        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let tmp_dir = loop {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".t{n:x}"));
            match std::fs::DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => break candidate,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let tmp_sock = tmp_dir.join("s");
        let _cleanup = Cleanup {
            sock: tmp_sock.clone(),
            dir: tmp_dir,
        };

        let name = tmp_sock.clone().to_fs_name::<GenericFilePath>()?;
        let listener = ListenerOptions::new()
            .name(name)
            .reclaim_name(false)
            .create_sync()?;
        std::fs::set_permissions(&tmp_sock, std::fs::Permissions::from_mode(0o600))?;
        std::fs::hard_link(&tmp_sock, &self.path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(io::ErrorKind::AddrInUse, e)
            } else {
                e
            }
        })?;
        Ok(listener)
    }

    #[cfg(windows)]
    fn bind(&self, access: Access) -> io::Result<Listener> {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        let owner_sid = current_user()?;
        let sddl = pipe_sddl(access, &owner_sid);
        let sddl = widestring::U16CString::from_str(&sddl)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        ListenerOptions::new()
            .name(self.name()?)
            .security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
            .create_sync()
    }

    fn name(&self) -> io::Result<interprocess::local_socket::Name<'static>> {
        self.path.clone().to_fs_name::<GenericFilePath>()
    }
}

/// Protected Windows named-pipe SDDL for `access`: full access for `owner_sid`
/// (the process token's user SID) and SYSTEM, plus read/write for authenticated
/// users under [`Access::Users`]; inherited ACEs are ignored.
///
/// Naming `owner_sid` explicitly avoids `OW` (Owner Rights), which resolves to
/// the object's owner — typically the `Administrators` group for an elevated
/// administrator rather than the user's own SID.
#[cfg(any(windows, test))]
fn pipe_sddl(access: Access, owner_sid: &str) -> String {
    match access {
        Access::Owner => format!("D:P(A;;GA;;;{owner_sid})(A;;GA;;;SY)"),
        Access::Users => format!("D:P(A;;GA;;;{owner_sid})(A;;GA;;;SY)(A;;GRGW;;;AU)"),
    }
}

/// Format the `$TMXR` value for a pane or a job: `-1` for no session, as
/// tmux writes `$TMUX`.
pub fn format_tmxr_env(endpoint: &Endpoint, server_pid: u32, session_id: Option<u32>) -> String {
    let session = session_id.map_or_else(|| "-1".to_owned(), |s| s.to_string());
    format!("{},{server_pid},{session}", endpoint.path.display())
}

/// Format the `$TMXR` value including the server's persistent `instance_id`
/// alongside its `server_pid`, so commands run inside adopted panes continue
/// to recognise their pane after a server restart.
pub fn format_tmxr_env_with_instance(
    endpoint: &Endpoint,
    server_pid: u32,
    instance_id: u64,
    session_id: Option<u32>,
) -> String {
    let session = session_id.map_or_else(|| "-1".to_owned(), |s| s.to_string());
    format!(
        "{},{server_pid}:{instance_id:x},{session}",
        endpoint.path.display()
    )
}

/// Parse `$TMXR` into `(endpoint path, server pid, optional instance id,
/// session id; None for -1)`. Accepts both `<path>,<pid>,<session>` and
/// `<path>,<pid>:<hex_instance_id>,<session>`. The path is split off from the
/// right, so a path containing commas still parses.
pub fn parse_tmxr_env_full(value: &str) -> Option<(PathBuf, u32, Option<u64>, Option<u32>)> {
    let mut parts = value.rsplitn(3, ',');
    let session = match parts.next()? {
        "-1" => None,
        s => Some(s.parse().ok()?),
    };
    let pid_part = parts.next()?;
    let (pid, instance) = match pid_part.split_once(':') {
        Some((p, inst)) => (p.parse().ok()?, Some(u64::from_str_radix(inst, 16).ok()?)),
        None => (pid_part.parse().ok()?, None),
    };
    let path = parts.next().filter(|p| !p.is_empty())?;
    Some((PathBuf::from(path), pid, instance, session))
}

/// Parse `$TMXR` into (endpoint path, server pid, session id; `None` for
/// `-1`). The path is split off from the right, so a path containing commas
/// still parses.
pub fn parse_tmxr_env(value: &str) -> Option<(PathBuf, u32, Option<u32>)> {
    parse_tmxr_env_full(value).map(|(path, pid, _, session)| (path, pid, session))
}

fn validate_label(label: &str) -> io::Result<()> {
    let ok = !label.is_empty()
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && label != "."
        && label != "..";
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid socket label {label:?}: use letters, digits, '-', '_' or '.'"),
        ))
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

/// Confirm the process at the other end of `stream` runs as the same user as
/// this process (effective uid on Unix, process token user SID on Windows).
pub fn verify_peer_is_owner(stream: &Stream) -> io::Result<()> {
    let owner = current_user()?;
    let peer = peer_user(stream)?;
    if peer == owner {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("peer user {peer} is not owner {owner}"),
        ))
    }
}

/// What to do where another user holds this one's socket.
#[cfg(unix)]
const ELSEWHERE: &str = "set TMXR_TMPDIR to a directory only you can write to";
/// What to do where another user holds this one's pipe.
#[cfg(windows)]
const ELSEWHERE: &str = "run this client elevated if the server is your own elevated one, \
                         else use another server name (-L or -S)";

/// `BUILTIN\Administrators`, which owns what an elevated process creates.
#[cfg(any(windows, test))]
const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

/// winerror.h's `ERROR_ACCESS_DENIED`.
#[cfg(any(windows, test))]
const ERROR_ACCESS_DENIED: i32 = 5;

/// What the security descriptor of a connected Windows pipe says.
#[cfg(any(windows, test))]
#[derive(Debug)]
struct PipeSecurity {
    /// The SID that owns the pipe.
    owner: String,
    /// It grants nothing to anyone but the asking user and `SYSTEM`.
    private: bool,
}

/// Whether a client takes the server of a Windows pipe. `own_label`: the path
/// is one of its user's label pipes; `me`: its user's SID; `server` asks for
/// the SID the server's process runs as.
#[cfg(any(windows, test))]
fn judge_pipe(
    own_label: bool,
    me: &str,
    pipe: &PipeSecurity,
    server: impl FnOnce() -> io::Result<String>,
) -> io::Result<()> {
    let refused = |why| Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    if pipe.owner != me {
        if !own_label {
            return Ok(());
        }
        if pipe.owner != ADMINISTRATORS_SID {
            return refused(format!("the pipe belongs to user {}", pipe.owner));
        }
    }
    // The pipe's owner and the server's process are checked separately.
    match server() {
        Ok(user) if user == me => Ok(()),
        Ok(user) => refused(format!("peer user {user} is not owner {me}")),
        // A plain client cannot open the process of its own user's elevated
        // server from another logon session (the server started over SSH).
        Err(e)
            if pipe.owner == ADMINISTRATORS_SID
                && pipe.private
                && e.raw_os_error() == Some(ERROR_ACCESS_DENIED) =>
        {
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// The user this process runs as: effective uid on Unix, token user SID on
/// Windows.
pub fn current_user() -> io::Result<String> {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and cannot fail.
        Ok(unsafe { libc::geteuid() }.to_string())
    }
    #[cfg(windows)]
    {
        win_user::current_user()
    }
}

/// The user the process at the other end of `stream` runs as: effective uid on
/// Unix (`SO_PEERCRED` / `LOCAL_PEERCRED` / `LOCAL_PEEREID`), token user SID
/// on Windows (from the pipe peer's process id).
pub fn peer_user(stream: &Stream) -> io::Result<String> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        peer_uid(stream).map(|uid| uid.to_string())
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    {
        use interprocess::local_socket::traits::StreamCommon as _;
        stream
            .peer_creds()?
            .euid()
            .map(|uid| uid.to_string())
            .ok_or_else(|| io::Error::other("the peer's user is unknown"))
    }
    #[cfg(windows)]
    {
        use interprocess::local_socket::traits::StreamCommon as _;
        let pid = stream
            .peer_creds()?
            .pid()
            .ok_or_else(|| io::Error::other("the peer's process is unknown"))?;
        win_user::process_user(pid)
    }
}

/// The uid at the other end of `stream`, as `SO_PEERCRED` gives it. The PID
/// beside it is not read: it is 0 for a peer outside this PID namespace (a
/// server on the host of a container), which `interprocess` takes for no
/// peer at all.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_uid(stream: &Stream) -> io::Result<libc::uid_t> {
    use std::os::fd::{
        AsFd as _,
        AsRawFd as _,
    };
    let Stream::UdSocket(socket) = stream;
    let mut cred = libc::ucred {
        pid: 0,
        uid: libc::uid_t::MAX,
        gid: 0,
    };
    let size = std::mem::size_of_val(&cred);
    let mut len = libc::socklen_t::try_from(size).map_err(io::Error::other)?;
    // SAFETY: `socket` keeps the descriptor open for the call; `cred` and
    // `len` are live, and `len` holds the size of `cred`, which bounds what
    // is written.
    let got = unsafe {
        libc::getsockopt(
            socket.as_fd().as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != size {
        return Err(io::Error::other("the peer's user is unknown"));
    }
    Ok(cred.uid)
}

/// Whether `uid`, read by `SO_PEERCRED`, is the peer's own. A user this user
/// namespace has no uid for reads as the overflow uid, whoever it is; only a
/// namespace that maps every uid to itself has none. `overflow` and `uid_map`
/// are the text of `/proc/sys/kernel/overflowuid` and `/proc/self/uid_map`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn uid_names_the_peer(uid: libc::uid_t, overflow: &str, uid_map: &str) -> bool {
    // The kernel's default, where it cannot be read.
    const OVERFLOW_UID: libc::uid_t = 65534;
    uid != overflow.trim().parse().unwrap_or(OVERFLOW_UID)
        || uid_map.split_whitespace().eq(["0", "0", "4294967295"])
}

#[cfg(windows)]
mod win_user {
    use std::io;
    use std::os::windows::io::{
        AsRawHandle as _,
        FromRawHandle as _,
        OwnedHandle,
    };

    use interprocess::local_socket::Stream;
    use windows_sys::Win32::Foundation::{
        ERROR_SUCCESS,
        HANDLE,
        LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW,
        GetSecurityInfo,
        SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE,
        ACE_HEADER,
        ACL,
        DACL_SECURITY_INFORMATION,
        GetAce,
        GetTokenInformation,
        OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR,
        PSID,
        TOKEN_QUERY,
        TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess,
        OpenProcess,
        OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// The SID of the user this process runs as.
    pub fn current_user() -> io::Result<String> {
        // SAFETY: GetCurrentProcess has no preconditions; its pseudo-handle
        // needs no closing.
        token_user(unsafe { GetCurrentProcess() })
    }

    /// winnt.h's `SYSTEM`, the local system account.
    const SYSTEM_SID: &str = "S-1-5-18";
    /// winnt.h's `ACCESS_ALLOWED_ACE_TYPE`.
    const ACCESS_ALLOWED: u8 = 0;

    /// Who owns the pipe `stream` is connected to, and whether it is closed
    /// to all but `me` and `SYSTEM`: read together from the connected handle.
    pub fn pipe_security(stream: &Stream, me: &str) -> io::Result<super::PipeSecurity> {
        use std::os::windows::io::AsHandle as _;
        let Stream::NamedPipe(pipe) = stream;
        let mut owner: PSID = std::ptr::null_mut();
        let mut list: *mut ACL = std::ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `pipe` keeps the handle open for the call; owner, list and
        // descriptor are live out-pointers, and nothing else is asked for.
        let error = unsafe {
            GetSecurityInfo(
                pipe.as_handle().as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &raw mut owner,
                std::ptr::null_mut(),
                &raw mut list,
                std::ptr::null_mut(),
                &raw mut descriptor,
            )
        };
        if error != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(error.cast_signed()));
        }
        let security = sid_string(owner).and_then(|owner| {
            // SAFETY: list is null or the descriptor's, alive until below.
            let private = unsafe { grants_only(list, &[me, SYSTEM_SID]) }?;
            Ok(super::PipeSecurity { owner, private })
        });
        // SAFETY: on success GetSecurityInfo allocated descriptor, which
        // owner and list point into; none is used after this.
        unsafe { LocalFree(descriptor) };
        security
    }

    /// Whether every entry of the access list `list` allows one of `sids`. A
    /// missing list allows everyone, and any other kind of entry counts
    /// against it.
    ///
    /// # Safety
    ///
    /// `list` is null or points to a valid access list.
    unsafe fn grants_only(list: *const ACL, sids: &[&str]) -> io::Result<bool> {
        if list.is_null() {
            return Ok(false);
        }
        // SAFETY: not null, so a valid list by the caller's promise.
        let count = unsafe { (*list).AceCount };
        for index in 0..u32::from(count) {
            let mut entry = std::ptr::null_mut();
            // SAFETY: list is valid and entry a live out-pointer.
            if unsafe { GetAce(list, index, &raw mut entry) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: GetAce gave an entry of the list, which begins with a
            // header.
            if unsafe { (*entry.cast::<ACE_HEADER>()).AceType } != ACCESS_ALLOWED {
                return Ok(false);
            }
            // SAFETY: an entry of this type is an ACCESS_ALLOWED_ACE, whose
            // SID begins at `SidStart`.
            let sid = unsafe { &raw mut (*entry.cast::<ACCESS_ALLOWED_ACE>()).SidStart };
            if !sids.contains(&sid_string(sid.cast())?.as_str()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The SID of the user `pid` runs as.
    pub fn process_user(pid: u32) -> io::Result<String> {
        // SAFETY: OpenProcess takes no pointers; a null result is an error.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: raw is a process handle OpenProcess just gave us to own.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        token_user(process.as_raw_handle())
    }

    /// The SID of the user `process` (a handle with query access) runs as.
    fn token_user(process: HANDLE) -> io::Result<String> {
        let mut raw: HANDLE = std::ptr::null_mut();
        // SAFETY: process is a valid handle; raw is a live out-pointer.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcessToken succeeded, so raw is a token we own.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut len = 0u32;
        // SAFETY: a null buffer of length 0 only asks for the size needed;
        // the call fails by design and len receives the size.
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                std::ptr::null_mut(),
                0,
                &raw mut len,
            )
        };
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        // u64s: aligned for TOKEN_USER, which the SID it points to follows.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: buf is writable for at least len bytes.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buf.as_mut_ptr().cast(),
                len,
                &raw mut len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if (len as usize) < std::mem::size_of::<TOKEN_USER>() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "token user buffer smaller than TOKEN_USER",
            ));
        }
        // SAFETY: on success buf starts with a TOKEN_USER (u64 alignment
        // covers its pointer field, and len >= size_of::<TOKEN_USER>()),
        // whose SID points into buf, alive here.
        let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
        sid_string(user.User.Sid)
    }

    /// The `S-1-5-…` form of `sid`.
    fn sid_string(sid: PSID) -> io::Result<String> {
        let mut out: *mut u16 = std::ptr::null_mut();
        // SAFETY: sid is a valid SID from a token or a security descriptor,
        // and out a live out-pointer.
        if unsafe { ConvertSidToStringSidW(sid, &raw mut out) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: on success out is a NUL-terminated wide string; it is read
        // up to the NUL, then freed with LocalFree as the API asks.
        let text = unsafe {
            let len = (0..).take_while(|&i| *out.add(i) != 0).count();
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(out, len));
            LocalFree(out.cast());
            text
        };
        Ok(text)
    }
}

#[cfg(unix)]
fn private_dir() -> PathBuf {
    let base = socket_base(|k| std::env::var_os(k));
    base.join(private_dir_name())
}

#[cfg(unix)]
fn private_dir_name() -> String {
    format!("tmxr-{}", current_uid())
}

#[cfg(unix)]
fn label_path(label: &str) -> io::Result<PathBuf> {
    Ok(private_dir().join(label))
}

/// The directory a label's socket directory is made in, reading the
/// environment through `var`: `$TMXR_TMPDIR`, else `$TMPDIR`, else `/tmp`.
/// Not `$XDG_RUNTIME_DIR`, as tmux does not use it either: logind removes it
/// when the user's last session ends, and with it the socket of a server
/// still running detached.
#[cfg(unix)]
fn socket_base(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    ["TMXR_TMPDIR", "TMPDIR"]
        .into_iter()
        .filter_map(var)
        .find(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

#[cfg(windows)]
fn label_path(label: &str) -> io::Result<PathBuf> {
    Ok(PathBuf::from(format!("{}{label}", label_prefix())))
}

/// What the pipe of each of this user's labels begins with.
#[cfg(windows)]
fn label_prefix() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_owned());
    // A backslash is the only character a pipe name cannot contain.
    let user = user.replace('\\', "_");
    format!(r"\\.\pipe\tmxr-{user}-")
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Create `dir` (and any missing parents) with mode `0700` if missing, then
/// insist on what [`check_private_dir`] does.
#[cfg(unix)]
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    check_private_dir(dir)
}

/// Insist `dir` is a directory (not a symlink) owned by us with no group or
/// other permissions: the same checks tmux applies to its socket directory.
#[cfg(unix)]
fn check_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir)?;
    let (why, fix) = if !meta.file_type().is_dir() {
        (
            "is not a directory",
            "remove it if it is yours, else set TMXR_TMPDIR to a directory only you can write to",
        )
    } else if meta.uid() != current_uid() {
        ("is owned by another user", ELSEWHERE)
    } else if meta.mode() & 0o077 != 0 {
        ("is accessible by other users", "run `chmod 700` on it")
    } else {
        return Ok(());
    };
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("socket directory {} {why}; {fix}", dir.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{
        Read,
        Write,
    };

    #[test]
    fn tmxr_env_round_trips_including_commas_in_the_path() {
        let ep = Endpoint {
            path: PathBuf::from("/tmp/a,b/default"),
        };
        let v = format_tmxr_env(&ep, 99, Some(3));
        assert_eq!(
            parse_tmxr_env(&v),
            Some((PathBuf::from("/tmp/a,b/default"), 99, Some(3)))
        );
        let v = format_tmxr_env(&ep, 99, None);
        assert!(v.ends_with(",99,-1"), "{v}");
        assert_eq!(
            parse_tmxr_env(&v),
            Some((PathBuf::from("/tmp/a,b/default"), 99, None))
        );
        assert_eq!(parse_tmxr_env("nonsense"), None);
        assert_eq!(parse_tmxr_env(",1,2"), None);

        let v = format_tmxr_env_with_instance(&ep, 99, 0xdead_beef_cafe_1234, Some(3));
        assert_eq!(
            parse_tmxr_env_full(&v),
            Some((
                PathBuf::from("/tmp/a,b/default"),
                99,
                Some(0xdead_beef_cafe_1234),
                Some(3),
            ))
        );
        assert_eq!(
            parse_tmxr_env(&v),
            Some((PathBuf::from("/tmp/a,b/default"), 99, Some(3)))
        );
        assert_eq!(parse_tmxr_env_full("/tmp/s,99:nothex,0"), None);
        assert_eq!(parse_tmxr_env_full("/tmp/s,99:,0"), None);
    }

    #[test]
    fn labels_are_restricted() {
        assert!(validate_label("default").is_ok());
        assert!(validate_label("work-2.x_y").is_ok());
        for bad in ["", ".", "..", "a/b", r"a\b", "a b"] {
            assert!(validate_label(bad).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn explicit_socket_wins_over_label() {
        let ep = Endpoint::resolve(Some(Path::new("/x/y")), Some("lbl")).unwrap();
        assert_eq!(ep.path(), Path::new("/x/y"));
    }

    #[test]
    fn slugs_name_the_label_safely() {
        let work = Endpoint::for_label("work.2").unwrap().slug();
        assert!(work.ends_with("work_2"), "{work}");
        assert_ne!(work, Endpoint::for_label("default").unwrap().slug());
        let ep = Endpoint::resolve(Some(Path::new("/run/a b")), None).unwrap();
        assert_eq!(ep.slug(), "a_b");
    }

    fn unique_endpoint(dir: &Path) -> Endpoint {
        let label = format!(
            "test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )
        .replace(['(', ')'], "");
        #[cfg(unix)]
        let path = dir.join("tmxr-test").join(label);
        #[cfg(windows)]
        let path = {
            let _ = dir;
            PathBuf::from(format!(r"\\.\pipe\tmxr-test-{label}"))
        };
        Endpoint { path }
    }

    #[test]
    fn listen_accept_connect_round_trip() {
        use interprocess::local_socket::traits::Listener as _;
        let tmp = tempfile::tempdir().unwrap();
        let ep = unique_endpoint(tmp.path());
        let listener = ep.listen(Access::Owner).unwrap();
        let server = std::thread::spawn(move || {
            let mut s = listener.accept().unwrap();
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).unwrap();
            s.write_all(&buf).unwrap();
        });
        let mut c = ep.connect().unwrap();
        c.write_all(b"ping").unwrap();
        let mut buf = [0u8; 4];
        c.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stale_socket_file_is_replaced_but_live_one_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let ep = unique_endpoint(tmp.path());
        let _live = ep.listen(Access::Owner).unwrap();
        assert_eq!(
            ep.listen(Access::Owner).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );

        // A crashed server leaves its socket file behind with nobody listening.
        let stale = Endpoint {
            path: ep.path().with_file_name("stale"),
        };
        drop(std::os::unix::net::UnixListener::bind(stale.path()).unwrap());
        assert!(stale.path().exists());
        stale.listen(Access::Owner).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn users_access_opens_the_socket_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let ep = unique_endpoint(tmp.path());
        let mode =
            |ep: &Endpoint| std::fs::metadata(ep.path()).unwrap().permissions().mode() & 0o777;
        let owner = ep.listen(Access::Owner).unwrap();
        assert_eq!(mode(&ep), 0o600);
        drop(owner);
        let _users = ep.listen(Access::Users).unwrap();
        assert_eq!(mode(&ep), 0o666);
    }

    #[test]
    fn only_label_sockets_are_in_the_private_dir() {
        let label = Endpoint::for_label("x").unwrap();
        assert_eq!(label.in_private_dir(), cfg!(unix));
        let explicit = Endpoint::resolve(Some(Path::new("/srv/shared/sock")), None).unwrap();
        assert!(!explicit.in_private_dir());
    }

    #[cfg(unix)]
    #[test]
    fn refreshing_renews_the_sockets_ctime_and_keeps_its_mode() {
        use std::os::unix::fs::MetadataExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let ep = unique_endpoint(tmp.path());
        let _listener = ep.listen(Access::Users).unwrap();
        let stat = || std::fs::metadata(&ep.path).unwrap();
        let before = stat();
        std::thread::sleep(std::time::Duration::from_millis(20));
        ep.refresh().unwrap();
        let after = stat();
        assert!(
            (after.ctime(), after.ctime_nsec()) > (before.ctime(), before.ctime_nsec()),
            "ctime not renewed"
        );
        assert_eq!(after.mode(), before.mode());
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_directory_is_not_the_runtime_directory() {
        let base = |vars: &[(&str, &str)]| {
            socket_base(|k| {
                vars.iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.into())
            })
        };
        let runtime = ("XDG_RUNTIME_DIR", "/run/user/1000");
        assert_eq!(base(&[runtime]), Path::new("/tmp"));
        assert_eq!(base(&[runtime, ("TMPDIR", "/var/t")]), Path::new("/var/t"));
        assert_eq!(
            base(&[("TMPDIR", "/var/t"), ("TMXR_TMPDIR", "/x")]),
            Path::new("/x")
        );
        assert_eq!(base(&[("TMXR_TMPDIR", ""), runtime]), Path::new("/tmp"));
    }

    #[cfg(unix)]
    #[test]
    fn group_readable_socket_dir_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("open");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = ensure_private_dir(&dir).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        ensure_private_dir(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn missing_parent_directories_are_created() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a").join("b").join("tmxr-1");
        ensure_private_dir(&dir).unwrap();
        assert!(dir.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn explicit_owner_socket_in_shared_dir_is_0600_and_works() {
        use interprocess::local_socket::traits::Listener as _;
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::Builder::new().prefix("tx").tempdir().unwrap();
        let shared = tmp.path().join("d");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ep = Endpoint::resolve(Some(&shared.join("s")), None).unwrap();
        assert!(!ep.in_private_dir());

        let listener = ep.listen(Access::Owner).unwrap();
        let mode = std::fs::metadata(ep.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // No temporary bind directory is left behind in the shared dir.
        let entries: Vec<_> = std::fs::read_dir(&shared)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("s")]);

        // Clients can connect and exchange bytes over the linked socket.
        let server = std::thread::spawn(move || {
            let mut s = listener.accept().unwrap();
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).unwrap();
            s.write_all(&buf).unwrap();
            listener
        });
        let mut client = ep.connect().unwrap();
        client.write_all(b"ping").unwrap();
        let mut buf = [0u8; 4];
        client.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");
        let listener = server.join().unwrap();

        // A live socket is not overwritten.
        assert_eq!(
            ep.listen(Access::Owner).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        drop(listener);

        // After the listener is dropped, the stale socket is replaced cleanly.
        let _rebound = ep.listen(Access::Owner).unwrap();
        let mode = std::fs::metadata(ep.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn holder_endpoints_are_distinct_private_and_short() {
        let srv_a = Endpoint::resolve(Some(Path::new("/srv/shared/sock-a")), None).unwrap();
        let srv_b = Endpoint::resolve(Some(Path::new("/srv/shared/sock-b")), None).unwrap();

        let h_a0 = Endpoint::holder(&srv_a, 0).unwrap();
        let h_a1 = Endpoint::holder(&srv_a, 1).unwrap();
        let h_b0 = Endpoint::holder(&srv_b, 0).unwrap();

        assert_eq!(h_a0, Endpoint::holder(&srv_a, 0).unwrap());
        assert_ne!(h_a0, h_a1);
        assert_ne!(h_a0, h_b0);
        assert_ne!(h_a1, h_b0);

        #[cfg(unix)]
        {
            assert!(h_a0.in_private_dir());
            assert!(
                h_a0.path().as_os_str().as_encoded_bytes().len() < 104,
                "holder path too long for sun_path: {}",
                h_a0.path().display()
            );
            let name = h_a0.path().file_name().unwrap().to_string_lossy();
            assert!(name.starts_with("h-") && name.ends_with("-0"), "{name}");
        }
        #[cfg(windows)]
        {
            let path = h_a0.path().to_string_lossy();
            let sid = current_user().unwrap();
            assert!(
                path.starts_with(&format!(r"\\.\pipe\tmxr-h-{sid}-")),
                "{path}"
            );
            assert!(path.ends_with("-0"), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_peers_user_is_read_from_the_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let ep = unique_endpoint(tmp.path());
        let _listener = ep.listen(Access::Owner).unwrap();
        let client = ep.connect().unwrap();
        assert_eq!(peer_user(&client).unwrap(), current_user().unwrap());
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn the_overflow_uid_names_a_peer_only_where_every_uid_is_mapped() {
        let all = "         0          0 4294967295\n";
        let one = "         0       1000          1\n";
        assert!(uid_names_the_peer(1000, "65534\n", one));
        assert!(uid_names_the_peer(65534, "65534\n", all));
        assert!(!uid_names_the_peer(65534, "65534\n", one));
        assert!(!uid_names_the_peer(65534, "65534\n", ""));
        // The kernel may be told another, and may not say.
        assert!(!uid_names_the_peer(99, "99\n", one));
        assert!(!uid_names_the_peer(65534, "", one));
    }

    #[test]
    fn verify_peer_is_owner_accepts_current_user_on_holder_endpoint() {
        use interprocess::local_socket::traits::Listener as _;

        let tmp = tempfile::tempdir().unwrap();
        let server_ep = Endpoint::resolve(
            Some(&tmp.path().join(format!("srv-{}", std::process::id()))),
            None,
        )
        .unwrap();
        let holder_ep = Endpoint::holder(&server_ep, 42).unwrap();
        let listener = holder_ep.listen(Access::Owner).unwrap();

        let server = std::thread::spawn(move || {
            let mut s = listener.accept().unwrap();
            verify_peer_is_owner(&s).unwrap();
            let mut buf = [0u8; 2];
            s.read_exact(&mut buf).unwrap();
            s.write_all(&buf).unwrap();
        });

        let mut client = holder_ep.connect().unwrap();
        verify_peer_is_owner(&client).unwrap();
        client.write_all(b"ok").unwrap();
        let mut buf = [0u8; 2];
        client.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ok");
        server.join().unwrap();
        let _ = holder_ep.release();
    }

    #[test]
    fn only_this_users_label_paths_are_held_to_its_own_server() {
        let at = |path: &str| {
            Endpoint::resolve(Some(Path::new(path)), None)
                .unwrap()
                .is_own_label()
        };
        assert!(Endpoint::for_label("work").unwrap().is_own_label());
        #[cfg(unix)]
        {
            let own = private_dir_name();
            // Named by `-S` or `$TMXR`, under another base directory too.
            assert!(at(&format!("/elsewhere/{own}/default")));
            assert!(!at(&format!("/elsewhere/{own}0/default")));
            assert!(!at(&format!("/elsewhere/{own}/deeper/default")));
            assert!(!at("/srv/shared/sock"));
            assert!(!at("sock"));
        }
        #[cfg(windows)]
        {
            let own = label_prefix();
            assert!(at(&format!("{own}default")));
            assert!(at(&format!("{}default", own.to_ascii_uppercase())));
            assert!(!at(r"\\.\pipe\tmxr-shared"));
        }
    }

    #[test]
    fn a_windows_pipes_server_is_judged_by_its_owner_and_process() {
        const ME: &str = "S-1-5-21-1-2-3-1001";
        const OTHER: &str = "S-1-5-21-1-2-3-1002";
        // winerror.h's `ERROR_INVALID_PARAMETER`: no such process.
        const GONE: i32 = 87;
        let takes = |own_label, owner: &str, private, server: Result<&str, i32>| {
            let pipe = PipeSecurity {
                owner: owner.to_owned(),
                private,
            };
            judge_pipe(own_label, ME, &pipe, || {
                server
                    .map(str::to_owned)
                    .map_err(io::Error::from_raw_os_error)
            })
            .is_ok()
        };
        // A label pipe: this user's or an elevated one, served by this user.
        assert!(takes(true, ME, true, Ok(ME)));
        assert!(takes(true, ADMINISTRATORS_SID, false, Ok(ME)));
        assert!(!takes(true, OTHER, true, Ok(ME)));
        assert!(!takes(true, ADMINISTRATORS_SID, true, Ok(OTHER)));
        // Another path: another user's pipe is left to the caller; this user's
        // pipe needs this user's process.
        assert!(takes(false, OTHER, false, Ok(OTHER)));
        assert!(!takes(false, ME, false, Ok(OTHER)));
        // A process that cannot be opened is taken only for an elevated
        // server's pipe that grants no other account anything.
        let denied = Err(ERROR_ACCESS_DENIED);
        assert!(takes(true, ADMINISTRATORS_SID, true, denied));
        assert!(!takes(true, ADMINISTRATORS_SID, false, denied));
        assert!(!takes(true, ME, true, denied));
        assert!(!takes(false, ME, true, denied));
        assert!(!takes(true, ADMINISTRATORS_SID, true, Err(GONE)));
    }

    #[cfg(windows)]
    #[test]
    fn a_pipes_list_says_whether_it_grants_only_its_owner() {
        for (name, access, private) in [
            ("owner", Access::Owner, true),
            ("users", Access::Users, false),
        ] {
            let path = format!(r"\\.\pipe\tmxr-test-list-{name}-{}", std::process::id());
            let ep = Endpoint {
                path: PathBuf::from(path),
            };
            let _listener = ep.listen(access).unwrap();
            let client = ep.connect().unwrap();
            let me = current_user().unwrap();
            let pipe = win_user::pipe_security(&client, &me).unwrap();
            assert_eq!(pipe.private, private, "{pipe:?}");
            assert!(
                pipe.owner == me || pipe.owner == ADMINISTRATORS_SID,
                "{pipe:?}"
            );
        }
    }

    #[test]
    fn windows_pipe_sddl_grants_explicit_owner_sid_not_ow() {
        let sid = "S-1-5-21-3623811015-3361044348-30300820-1013";
        let owner = pipe_sddl(Access::Owner, sid);
        assert_eq!(owner, format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)"));
        assert!(!owner.contains("OW"), "Owner SDDL must not use OW: {owner}");

        let users = pipe_sddl(Access::Users, sid);
        assert_eq!(
            users,
            format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)(A;;GRGW;;;AU)")
        );
        assert!(!users.contains("OW"), "Users SDDL must not use OW: {users}");
    }
}
