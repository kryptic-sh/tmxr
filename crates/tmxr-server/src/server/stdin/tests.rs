use tmxr_proto::{
    ClientMsg,
    Hello,
    PROTOCOL_VERSION,
    ServerMsg,
};

use super::{
    ClientStdin,
    STDIN_MAX_BYTES,
};
use crate::cmds::{
    Ctx,
    Outcome,
    run_argv_list,
};
use crate::model::Environment;
use crate::server::Server;
use crate::server::testing::with_client;

fn hello() -> Hello {
    Hello {
        protocol: PROTOCOL_VERSION,
        version: String::new(),
        cwd: String::new(),
        pid: 0,
        env: Vec::new(),
        terminal: None,
    }
}

fn command(argv: &[&str]) -> ClientMsg {
    ClientMsg::Command(argv.iter().map(|&s| s.to_owned()).collect())
}

#[test]
fn input_past_the_limit_is_refused_and_none_of_it_is_kept() {
    let mut stdin = ClientStdin::default();
    stdin.push(b"ab".to_vec(), 4);
    stdin.push(b"cd".to_vec(), 4);
    assert_eq!(stdin, ClientStdin::Held(b"abcd".to_vec()));
    stdin.push(b"e".to_vec(), 4);
    assert_eq!(stdin, ClientStdin::Refused);
    // Nothing starts it again.
    stdin.push(b"f".to_vec(), 4);
    assert_eq!(stdin, ClientStdin::Refused);
    // Nor does taking it.
    assert!(stdin.take().is_err());
    stdin.push(b"g".to_vec(), 4);
    assert_eq!(stdin, ClientStdin::Refused);

    let mut one_piece = ClientStdin::default();
    one_piece.push(b"abcde".to_vec(), 4);
    assert_eq!(one_piece, ClientStdin::Refused);
}

#[test]
fn a_command_after_input_past_the_limit_is_not_run_and_says_why() {
    let (mut srv, rx) = with_client(Some(hello()));
    srv.stdin_piece(1, b"abc".to_vec(), 4);
    srv.stdin_piece(1, b"de".to_vec(), 4);
    srv.client_msg(1, command(&["set-buffer", "text"]));
    let Ok(ServerMsg::CommandResult { status, stderr, .. }) = rx.try_recv() else {
        panic!("no reply");
    };
    assert_eq!(status, 1);
    assert!(stderr.contains("limit"), "{stderr}");
    assert!(srv.buffers.is_empty());
    assert!(!srv.clients.contains_key(&1));
}

#[test]
fn input_within_the_limit_reaches_the_command_that_reads_it() {
    let (mut srv, rx) = with_client(Some(hello()));
    srv.client_msg(1, ClientMsg::Stdin(b"ab".to_vec()));
    srv.client_msg(1, ClientMsg::Stdin(b"cd".to_vec()));
    srv.client_msg(1, command(&["load-buffer", "-"]));
    let Ok(ServerMsg::CommandResult { status, stderr, .. }) = rx.try_recv() else {
        panic!("no reply");
    };
    assert_eq!(status, 0, "{stderr}");
    assert_eq!(srv.buffers[0].data, "abcd");
}

#[test]
fn input_that_was_taken_leaves_room_for_more() {
    let mut stdin = ClientStdin::default();
    stdin.push(b"abcd".to_vec(), 4);
    assert_eq!(stdin.take(), Ok(Some(b"abcd".to_vec())));
    assert_eq!(stdin.take(), Ok(None));
    stdin.push(b"e".to_vec(), 4);
    assert_eq!(stdin.take(), Ok(Some(b"e".to_vec())));
}

/// Holds the production limit, so allocates that much.
#[test]
fn a_client_that_sends_more_than_the_limit_is_refused_its_command() {
    let (mut srv, rx) = with_client(Some(hello()));
    srv.client_msg(1, ClientMsg::Stdin(vec![0; STDIN_MAX_BYTES]));
    srv.client_msg(1, ClientMsg::Stdin(vec![0]));
    srv.client_msg(1, command(&["load-buffer", "-"]));
    let Ok(ServerMsg::CommandResult { status, stderr, .. }) = rx.try_recv() else {
        panic!("no reply");
    };
    assert_eq!(status, 1);
    assert!(stderr.contains("limit"), "{stderr}");
    assert!(srv.buffers.is_empty());
    assert!(!srv.clients.contains_key(&1));
}

/// A server whose client 1 has had its input refused, and a context for a
/// command of its list in a session's pane, as one that runs after a wait.
fn refused_in_a_session() -> (Server, Ctx) {
    let (mut srv, _rx) = with_client(Some(hello()));
    let session = srv
        .new_session(
            Some("a".into()),
            std::env::temp_dir(),
            Environment::default(),
            None,
            None,
            (80, 23),
        )
        .unwrap();
    srv.stdin_piece(1, b"abcde".to_vec(), 4);
    let ctx = Ctx {
        pane: srv.active_pane_of_session(session),
        ..srv.ctx_of(1)
    };
    (srv, ctx)
}

fn run(srv: &mut Server, ctx: &Ctx, argv: &[&str]) -> Outcome {
    let argv: Vec<String> = argv.iter().map(|&s| s.to_owned()).collect();
    run_argv_list(srv, ctx, &argv)
}

fn assert_refused(out: &Outcome) {
    assert_ne!(out.status, 0);
    assert!(out.stderr.contains("limit"), "{}", out.stderr);
}

#[test]
fn load_buffer_says_that_its_input_was_over_the_limit() {
    let (mut srv, ctx) = refused_in_a_session();
    assert_refused(&run(&mut srv, &ctx, &["load-buffer", "-"]));
    assert!(srv.buffers.is_empty());
}

#[test]
fn split_window_makes_no_pane_for_input_over_the_limit() {
    let (mut srv, ctx) = refused_in_a_session();
    let panes = srv.panes.len();
    assert_refused(&run(&mut srv, &ctx, &["split-window", "-I"]));
    assert_eq!(srv.panes.len(), panes);
}

#[test]
fn display_message_says_that_its_input_was_over_the_limit() {
    let (mut srv, ctx) = refused_in_a_session();
    let out = run(&mut srv, &ctx, &["split-window", "-d", ""]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    let empty = Ctx {
        pane: srv.panes.keys().next_back().copied(),
        ..ctx
    };
    assert_refused(&run(&mut srv, &empty, &["display-message", "-I"]));
}
