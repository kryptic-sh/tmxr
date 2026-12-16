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

use std::io;
use std::path::{Path, PathBuf};

use interprocess::local_socket::traits::Stream as _;
use interprocess::local_socket::{GenericFilePath, Listener, ListenerOptions, Stream, ToFsName};

/// Environment variable set in every pane: `<endpoint>,<server pid>,<session id>`.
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

    /// Whether this is a label's socket, in tmxr's own per-user directory,
    /// which other users cannot reach whatever the socket's own mode.
    pub fn in_private_dir(&self) -> bool {
        #[cfg(unix)]
        {
            label_path(DEFAULT_LABEL).is_ok_and(|p| p.parent() == self.path.parent())
        }
        #[cfg(windows)]
        {
            false
        }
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
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        use std::sync::atomic::{AtomicU64, Ordering};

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
        // Protected DACL: full access for the pipe's owner (the user running
        // the server) and SYSTEM, and with `Users` read and write for
        // authenticated users; inherited ACEs ignored.
        let sddl = match access {
            Access::Owner => "D:P(A;;GA;;;OW)(A;;GA;;;SY)",
            Access::Users => "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GRGW;;;AU)",
        };
        let sddl = widestring::U16CString::from_str(sddl)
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

/// Format the `$TMXR` value for a pane or a job: `-1` for no session, as
/// tmux writes `$TMUX`.
pub fn format_tmxr_env(endpoint: &Endpoint, server_pid: u32, session_id: Option<u32>) -> String {
    let session = session_id.map_or_else(|| "-1".to_owned(), |s| s.to_string());
    format!("{},{server_pid},{session}", endpoint.path.display())
}

/// Parse `$TMXR` into (endpoint path, server pid, session id; `None` for
/// `-1`). The path is split off from the right, so a path containing commas
/// still parses.
pub fn parse_tmxr_env(value: &str) -> Option<(PathBuf, u32, Option<u32>)> {
    let mut parts = value.rsplitn(3, ',');
    let session = match parts.next()? {
        "-1" => None,
        s => Some(s.parse().ok()?),
    };
    let pid = parts.next()?.parse().ok()?;
    let path = parts.next().filter(|p| !p.is_empty())?;
    Some((PathBuf::from(path), pid, session))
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

#[cfg(unix)]
fn label_path(label: &str) -> io::Result<PathBuf> {
    let base = socket_base(|k| std::env::var_os(k));
    Ok(base.join(format!("tmxr-{}", current_uid())).join(label))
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
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_owned());
    // A backslash is the only character a pipe name cannot contain.
    let user = user.replace('\\', "_");
    Ok(PathBuf::from(format!(r"\\.\pipe\tmxr-{user}-{label}")))
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Create `dir` (and any missing parents) with mode `0700` if missing, then
/// insist it is a directory
/// (not a symlink) owned by us with no group or other permissions — the same
/// checks tmux applies to its socket directory.
#[cfg(unix)]
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    let problem = if !meta.file_type().is_dir() {
        Some("is not a directory")
    } else if meta.uid() != current_uid() {
        Some("is owned by another user")
    } else if meta.mode() & 0o077 != 0 {
        Some("is accessible by other users")
    } else {
        None
    };
    match problem {
        Some(why) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("socket directory {} {why}", dir.display()),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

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
}
