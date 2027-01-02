use std::sync::mpsc;

use tmxr_command::MouseLocation;
use tmxr_proto::ServerMsg;
use ttyr::event::{
    KeyModifiers,
    MouseButton,
    MouseEvent,
    MouseEventKind,
};

use crate::cmds::{
    Ctx,
    expand_for,
    run_string,
};
use crate::copy::add_to_view;
use crate::model::{
    Environment,
    PaneId,
    SessionId,
};
use crate::mouse::MouseTarget;
use crate::server::Server;
use crate::vars::mouse_var;

/// A server with client 1 and no session yet, and what it sends the client.
fn server() -> (Server, mpsc::Receiver<ServerMsg>) {
    crate::server::testing::attached(false)
}

/// A new session's only pane, which has printed `output`.
fn pane_showing(srv: &mut Server, name: &str, output: &str) -> (SessionId, PaneId) {
    let sid = srv
        .new_session(
            Some(name.into()),
            std::path::PathBuf::from("/"),
            Environment::default(),
            None,
            None,
            (80, 24),
        )
        .unwrap();
    let pid = srv.active_pane_of_session(sid).unwrap();
    srv.panes
        .get_mut(&pid)
        .unwrap()
        .emu
        .process(output.as_bytes());
    (sid, pid)
}

/// `text` written under a link to `uri`.
fn linked(uri: &str, text: &str) -> String {
    format!("\x1b]8;;{uri}\x07{text}\x1b]8;;\x07")
}

fn run(srv: &mut Server, line: &str) {
    let out = run_string(srv, &Ctx::owner(), line);
    assert_eq!(out.status, 0, "{line}: {}", out.stderr);
}

fn cursor_hyperlink(srv: &Server, pane: PaneId) -> String {
    expand_for(srv, &Ctx::owner(), Some(pane), "#{copy_cursor_hyperlink}")
}

/// `#{mouse_hyperlink}` with the mouse on the first cell of `pane`.
fn mouse_hyperlink(srv: &Server, session: SessionId, pane: PaneId) -> String {
    let (col, row) = (srv.panes[&pane].rect.x, srv.panes[&pane].rect.y);
    let mouse = MouseTarget {
        event: MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        },
        location: MouseLocation::Pane,
        col,
        row,
        session,
        window: None,
        pane: Some(pane),
        border: None,
        grab: 0,
        ignore: false,
    };
    mouse_var(srv, Some(1), &mouse, "mouse_hyperlink").unwrap()
}

/// Each linked character of the frame client 1 is sent, with its link.
fn drawn_links(srv: &Server) -> Vec<(String, String)> {
    let mut term = ratatui::Terminal::new(crate::backend::AnsiBackend::new(80, 24)).unwrap();
    crate::render::draw(srv, 1, &mut term, None);
    let mut vt = vt1k::Parser::new(24.try_into().unwrap(), 80.try_into().unwrap(), 0);
    vt.process(&term.backend_mut().take());
    let screen = vt.screen();
    (0..24)
        .flat_map(|row| (0..80).filter_map(move |col| screen.cell(row, col)))
        .filter_map(|cell| {
            let link = screen.hyperlink(cell.hyperlink_id()?)?;
            Some((cell.contents().to_owned(), link.uri.clone()))
        })
        .collect()
}

fn pair(text: &str, uri: &str) -> (String, String) {
    (text.to_owned(), uri.to_owned())
}

/// The source's link and the target's own have the same number, each the
/// first of its screen.
fn copy_of_another_pane() -> (
    Server,
    mpsc::Receiver<ServerMsg>,
    PaneId,
    (SessionId, PaneId),
) {
    let (mut srv, rx) = server();
    let output = format!("{}\r", linked("https://source.example", "s"));
    let (_, source) = pane_showing(&mut srv, "source", &output);
    let output = format!("{}\r", linked("https://own.example", "o"));
    let (sid, target) = pane_showing(&mut srv, "target", &output);
    srv.attach(1, sid);
    run(&mut srv, &format!("copy-mode -s %{source} -t %{target}"));
    (srv, rx, source, (sid, target))
}

#[test]
fn a_copy_of_another_pane_shows_that_panes_links() {
    let (srv, _rx, _, (sid, target)) = copy_of_another_pane();
    assert_eq!(cursor_hyperlink(&srv, target), "https://source.example");
    assert_eq!(mouse_hyperlink(&srv, sid, target), "https://source.example");
    assert_eq!(drawn_links(&srv), [pair("s", "https://source.example")]);
}

#[test]
fn view_mode_shows_the_links_of_its_own_text() {
    let (mut srv, _rx) = server();
    let output = linked("https://own.example", "o");
    let (sid, pane) = pane_showing(&mut srv, "view", &output);
    srv.attach(1, sid);
    add_to_view(&mut srv, pane, &linked("https://view.example", "v"));
    assert_eq!(cursor_hyperlink(&srv, pane), "https://view.example");
    assert_eq!(mouse_hyperlink(&srv, sid, pane), "https://view.example");
    assert_eq!(drawn_links(&srv), [pair("v", "https://view.example")]);
}

#[test]
fn text_added_to_view_mode_keeps_each_lines_link() {
    let (mut srv, _rx) = server();
    let (sid, pane) = pane_showing(&mut srv, "view", "");
    srv.attach(1, sid);
    add_to_view(&mut srv, pane, &linked("https://first.example", "a"));
    add_to_view(&mut srv, pane, &linked("https://second.example", "b"));
    assert_eq!(
        drawn_links(&srv),
        [
            pair("a", "https://first.example"),
            pair("b", "https://second.example"),
        ]
    );
}

/// A reset gives the pane a new link table, whose numbers start again.
#[test]
fn a_terminal_reset_leaves_an_open_copy_its_links() {
    let (mut srv, _rx) = server();
    let output = format!("{}\r", linked("https://before.example", "a"));
    let (sid, pane) = pane_showing(&mut srv, "reset", &output);
    srv.attach(1, sid);
    run(&mut srv, &format!("copy-mode -t %{pane}"));
    let output = format!("\x1bc{}\r", linked("https://after.example", "b"));
    srv.panes
        .get_mut(&pane)
        .unwrap()
        .emu
        .process(output.as_bytes());
    assert_eq!(cursor_hyperlink(&srv, pane), "https://before.example");
    assert_eq!(drawn_links(&srv), [pair("a", "https://before.example")]);
}

#[test]
fn clearing_a_panes_links_clears_them_from_its_copy_mode() {
    let (mut srv, _rx) = server();
    let output = format!("{}\r", linked("https://own.example", "o"));
    let (_, pane) = pane_showing(&mut srv, "own", &output);
    run(&mut srv, &format!("copy-mode -t %{pane}"));
    assert_eq!(cursor_hyperlink(&srv, pane), "https://own.example");
    run(&mut srv, &format!("clear-history -H -t %{pane}"));
    assert_eq!(cursor_hyperlink(&srv, pane), "");
}

#[test]
fn clearing_a_panes_links_clears_them_from_copies_of_it() {
    let (mut srv, _rx, source, (_, target)) = copy_of_another_pane();
    run(&mut srv, &format!("clear-history -H -t %{source}"));
    assert_eq!(cursor_hyperlink(&srv, target), "");
}
