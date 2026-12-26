//! Whom a client talks to: it sends nothing to a server it has no reason to
//! trust, and runs nothing for one that has not attached it. A listener of
//! another user's needs a second account, which only CI's access step has.

use interprocess::local_socket::traits::Listener as _;
use tmxr_proto::socket::{
    Access,
    Endpoint,
};
use tmxr_proto::{
    ClientMsg,
    ServerMsg,
    read_msg,
    write_msg,
};

use super::*;

/// Listen at `path` as something that is no server, and report each
/// connection that sends a byte.
#[cfg(unix)]
fn bait(path: &Path) -> std::sync::mpsc::Receiver<()> {
    let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            if stream.read(&mut [0]).is_ok_and(|n| n > 0) {
                // Before the stream closes, which lets the client go on.
                let _ = sent.send(());
            }
        }
    });
    received
}

/// The name of the directory `t`'s label socket is in.
#[cfg(unix)]
fn socket_dir(t: &Tmxr) -> PathBuf {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    t.dir.path().join("sock").join(format!("tmxr-{uid}"))
}

/// `args` fail saying `why`, and nothing reached the listener: not even a
/// command that starts a server takes the refusal for no server.
#[cfg(unix)]
fn assert_refused(t: &Tmxr, why: &str, sent: &std::sync::mpsc::Receiver<()>) {
    for args in [&["ls"][..], &["new-session", "-d"]] {
        let out = t.output(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(err.contains(why), "{args:?}: {err}");
        assert!(sent.try_recv().is_err(), "{args:?} sent to the listener");
    }
}

#[cfg(unix)]
#[test]
fn a_socket_directory_open_to_others_is_sent_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = Tmxr::new("open");
    let dir = socket_dir(&t);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sent = bait(&dir.join(&t.label));
    assert_refused(&t, "is accessible by other users; run `chmod 700`", &sent);
}

#[cfg(unix)]
#[test]
fn a_socket_directory_that_is_a_symlink_is_sent_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = Tmxr::new("link");
    let dir = socket_dir(&t);
    let real = dir.with_file_name("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&real, &dir).unwrap();
    let sent = bait(&real.join(&t.label));
    assert_refused(&t, "is not a directory", &sent);
}

#[test]
fn a_command_from_a_server_that_never_attached_the_client_is_not_run() {
    let t = Tmxr::new("noattach");
    #[cfg(unix)]
    let path = t.dir.path().join("s").display().to_string();
    #[cfg(windows)]
    let path = format!(r"\\.\pipe\tmxr-test-noattach-{}", std::process::id());
    let endpoint = Endpoint::resolve(Some(Path::new(&path)), None).unwrap();
    let listener = endpoint.listen(Access::Owner).unwrap();
    let server = std::thread::spawn(move || {
        let stream = listener.accept().unwrap();
        while !matches!(
            read_msg::<_, ClientMsg>(&mut &stream)
                .unwrap()
                .expect("the client hung up before its command"),
            ClientMsg::Command(_)
        ) {}
        let detached = ServerMsg::Detached {
            reason: "not attached".into(),
            hangup: false,
            // Running it would fail the client.
            exec: Some(vec!["tmxr-test-no-such-program".into()]),
        };
        write_msg(&mut &stream, &detached).unwrap();
        // Held open until the client has read it and gone.
        let _ = read_msg::<_, ClientMsg>(&mut &stream);
    });
    let out = t.output_at(&path, &["ls"]);
    server.join().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("[not attached]"),
        "{out:?}"
    );
}
