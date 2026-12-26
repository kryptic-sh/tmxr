//! `pipe-pane`: a pane's output copied to a shell command's standard input
//! (`-O`, the default), and with `-I` the command's output typed into the
//! pane, as tmux does it (`pipe-pane 'cat >> ~/pane.log'`).

use std::io::{
    Read as _,
    Write as _,
};
use std::process::{
    Child,
    Stdio,
};
use std::sync::mpsc::{
    Sender,
    SyncSender,
    sync_channel,
};
use std::sync::{
    Arc,
    Condvar,
    Mutex,
    PoisonError,
};
use std::time::Duration;

use crate::model::PaneId;
use crate::server::Event;

/// Output chunks waiting for a slow command before more are dropped: the
/// server never waits on a pipe.
const QUEUE_CHUNKS: usize = 1024;

/// How often a pipe child's waiter thread checks for natural exit when not
/// woken by an I/O thread or `Drop`.
const PIPE_POLL: Duration = Duration::from_millis(50);

/// What a pipe carries: the pane's output to the command (`-O`), the
/// command's output into the pane (`-I`), or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Direction {
    pub output: bool,
    pub input: bool,
}

/// Signal sent from `Drop` to a pipe child's waiter thread to stop and reap it.
#[derive(Debug, Default)]
struct PipeStop {
    stopped: bool,
    kill: bool,
}

/// A pane's open pipe: the waiter signal, and the thread feeding its input.
#[derive(Debug)]
pub struct PanePipe {
    /// Which pipe this is, so input and exit notifications from one since
    /// closed are dropped.
    pub id: u64,
    tx: Option<SyncSender<Vec<u8>>>,
    /// The command types into the pane, and may never read its input to its
    /// end: closing the pipe kills it.
    input: bool,
    stop: Arc<(Mutex<PipeStop>, Condvar)>,
}

impl PanePipe {
    /// Start `line` with the shell (`default-shell`, when set) in `env`:
    /// its input fed from the pane with `-O`, its output sent to `pane` as
    /// [`Event::PipeInput`] with `-I`, and [`Event::PipeEnded`] emitted when
    /// the command exits on its own.
    pub fn open(
        id: u64,
        (line, default_shell, env): (&str, Option<&str>, &crate::server::ChildEnv),
        dir: Direction,
        pane: PaneId,
        events: Sender<Event>,
    ) -> std::io::Result<Self> {
        let argv = crate::util::shell_command(line, default_shell);
        let piped = |on: bool| if on { Stdio::piped() } else { Stdio::null() };
        let mut cmd = tmxr_term::child::command(&argv[0]);
        env.apply(&mut cmd);
        let mut child = cmd
            .args(&argv[1..])
            .stdin(piped(dir.output))
            .stdout(piped(dir.input))
            .stderr(Stdio::null())
            .spawn()?;
        let stop = Arc::new((Mutex::new(PipeStop::default()), Condvar::new()));
        let tx = match child.stdin.take() {
            Some(mut stdin) => {
                let (tx, rx) = sync_channel::<Vec<u8>>(QUEUE_CHUNKS);
                let out_stop = Arc::clone(&stop);
                std::thread::Builder::new()
                    .name("tmxr-pipe-pane".into())
                    .spawn(move || {
                        // Ends when the pipe closes (the sender goes) or the
                        // command stops reading.
                        for chunk in rx {
                            if stdin
                                .write_all(&chunk)
                                .and_then(|()| stdin.flush())
                                .is_err()
                            {
                                out_stop.1.notify_all();
                                break;
                            }
                        }
                    })
                    .map_err(|e| abandon(&mut child, e))?;
                Some(tx)
            }
            None => None,
        };
        let mut in_reader = if let Some(mut stdout) = child.stdout.take() {
            let input_events = events.clone();
            let in_stop = Arc::clone(&stop);
            let handle = std::thread::Builder::new()
                .name("tmxr-pipe-pane-in".into())
                .spawn(move || {
                    let mut buf = [0u8; 8192];
                    // Ends when the command closes its output or exits.
                    while let Ok(n) = stdout.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let ev = Event::PipeInput {
                            pane,
                            pipe: id,
                            bytes: buf[..n].to_vec(),
                        };
                        if input_events.send(ev).is_err() {
                            break;
                        }
                    }
                    in_stop.1.notify_all();
                })
                .map_err(|e| abandon(&mut child, e))?;
            Some(handle)
        } else {
            None
        };
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let wait_child = Arc::clone(&child_slot);
        let wait_stop = Arc::clone(&stop);
        let waiter = std::thread::Builder::new()
            .name("tmxr-pipe-wait".into())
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
                            let _ = events.send(Event::PipeEnded { pane, pipe: id });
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
                        if kill && let Err(e) = child.kill() {
                            tracing::debug!("pipe-pane: could not stop the command: {e}");
                        }
                        if let Err(e) = child.wait() {
                            tracing::warn!("pipe-pane: could not reap the command: {e}");
                        }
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
                return Err(abandon(&mut child, e));
            }
            return Err(e);
        }
        Ok(Self {
            id,
            tx,
            input: dir.input,
            stop,
        })
    }

    /// Hand the command a chunk of the pane's output, dropping it if the
    /// command has fallen too far behind or has stopped.
    pub fn send(&self, bytes: &[u8]) {
        if let Some(tx) = &self.tx {
            // Full or stopped: the chunk is dropped, by design (QUEUE_CHUNKS).
            let _ = tx.try_send(bytes.to_vec());
        }
    }
}

/// A thread for `child`'s pipe could not be started: stop and reap the
/// command, so no pipe is left running unseen, and hand back `e`. It is
/// reaped here, on the server's thread, rather than off it as its drop does:
/// a thread just failed to start, so a reaping thread likely would too.
fn abandon(child: &mut Child, e: std::io::Error) -> std::io::Error {
    if let Err(k) = child.kill() {
        tracing::debug!("pipe-pane: could not stop the command: {k}");
    }
    if let Err(w) = child.wait() {
        tracing::warn!("pipe-pane: could not reap the command: {w}");
    }
    e
}

impl Drop for PanePipe {
    /// Closing the pipe ends the command's input, as tmux does: a
    /// `cat`-like command writes what it has and finishes. One typing into
    /// the pane (`-I`) is killed, as it may never finish. It is reaped off
    /// the server's thread by the waiter thread, so a slow one never holds
    /// the server up.
    fn drop(&mut self) {
        drop(self.tx.take());
        let (lock, cvar) = &*self.stop;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.stopped = true;
        guard.kill = self.input;
        cvar.notify_all();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt as _;

    #[test]
    fn an_abandoned_command_is_killed_and_reaped() {
        let mut child = tmxr_term::child::command("sleep").arg("3").spawn().unwrap();
        let pid = child.id().to_string();
        let e = abandon(&mut child, std::io::Error::other("no thread"));
        assert_eq!(e.to_string(), "no thread", "the error is handed back");
        // Reaped already: a zombie, or a running command, would still
        // answer a signal.
        let alive = tmxr_term::child::command("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!alive.success(), "pid {pid} is still there");
        // The status `abandon` collected: killed, not run to its end.
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL), "killed: {status}");
    }

    #[test]
    fn input_pipe_delivers_all_bytes_before_pipe_ended() {
        let (tx, rx) = std::sync::mpsc::channel();
        let env = crate::server::ChildEnv::default();
        let _pipe = PanePipe::open(
            7,
            ("printf 'hello-pipe'", Some("/bin/sh"), &env),
            Direction {
                output: false,
                input: true,
            },
            42,
            tx,
        )
        .unwrap();

        let mut received = Vec::new();
        let mut ended = false;
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Event::PipeInput { pane, pipe, bytes }) => {
                    assert!(!ended, "PipeInput arrived after PipeEnded");
                    assert_eq!((pane, pipe), (42, 7));
                    received.extend_from_slice(&bytes);
                }
                Ok(Event::PipeEnded { pane, pipe }) => {
                    assert!(!ended, "duplicate PipeEnded");
                    assert_eq!((pane, pipe), (42, 7));
                    ended = true;
                }
                Ok(_) => panic!("unexpected event from pipe"),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for pipe channel to close");
                }
            }
        }
        assert!(ended, "expected PipeEnded after child exit");
        assert_eq!(received, b"hello-pipe");
    }

    #[test]
    fn output_pipe_emits_pipe_ended_when_command_exits() {
        let (tx, rx) = std::sync::mpsc::channel();
        let env = crate::server::ChildEnv::default();
        let _pipe = PanePipe::open(
            9,
            ("true", Some("/bin/sh"), &env),
            Direction {
                output: true,
                input: false,
            },
            13,
            tx,
        )
        .unwrap();

        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::PipeEnded { pane, pipe }) => assert_eq!((pane, pipe), (13, 9)),
            Ok(_) => panic!("expected PipeEnded, got another event"),
            Err(e) => panic!("expected PipeEnded, got recv error: {e}"),
        }
    }
}
