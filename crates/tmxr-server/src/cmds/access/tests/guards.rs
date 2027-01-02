//! Admission, the message log, paste detection and where a client's
//! authority reaches menus, mouse binds and `server-access`.

use std::sync::mpsc;

use tmxr_proto::ClientMsg;
use ttyr::event::{
    Event as TermEvent,
    KeyCode,
    KeyModifiers,
    MouseButton,
    MouseEvent,
    MouseEventKind,
};

use super::{
    ATTACHED,
    BOTH,
    Fixture,
    ReadOnly,
    WRITER,
    add_client,
    fixture,
};
use crate::access::lock;
use crate::overlay::Overlay;
use crate::server::Event;
use crate::server::testing::input;

const GUEST: &str = "guest";

fn option<'a>(f: &'a Fixture, name: &str) -> Option<&'a str> {
    f.srv.cfg.options.get(name).map(String::as_str)
}

/// The guest's connection reaching the server, as the accept thread sends it.
fn connect(f: &mut Fixture) -> mpsc::Receiver<tmxr_proto::ServerMsg> {
    let (tx, rx) = mpsc::sync_channel(8);
    f.srv.handle_event(Event::Connected {
        id: 9,
        tx,
        user: GUEST.into(),
    });
    rx
}

#[test]
fn a_connection_takes_the_access_its_user_has_when_the_server_takes_it() {
    for write in [false, true] {
        let mut f = fixture();
        // As `server-access -r` or `-w` leaves it after the accept.
        lock(&f.srv.acl).allow(GUEST.into(), GUEST.into(), write);
        let _rx = connect(&mut f);
        assert_eq!(f.srv.clients[&9].read_only(), !write);
    }
}

#[test]
fn a_connection_of_a_user_no_longer_admitted_is_closed() {
    let mut f = fixture();
    let rx = connect(&mut f);
    assert!(!f.srv.clients.contains_key(&9));
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn what_a_read_only_client_causes_is_not_logged() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = fixture();
        f.write(&["set-buffer", "text"]);
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        f.srv.messages.clear();
        f.srv.run_bind(ATTACHED, "display-message shown", None);
        f.srv.run_bind(ATTACHED, "has-session -t nosuch", None);
        // A writer's goes to the pane's view mode, not to a message.
        f.srv.run_bind(ATTACHED, "display-message -p printed", None);
        f.srv
            .handle_event(Event::Msg(ATTACHED, ClientMsg::LockFailed("locked".into())));
        let logged = if how.is_none() { 3 } else { 0 };
        assert_eq!(f.srv.messages.len(), logged, "{how:?}");
        if let Some(how) = how {
            // A picker's refusals.
            f.run(ATTACHED, &["choose-tree", "-w"]);
            f.key(ATTACHED, KeyCode::Down);
            f.key(ATTACHED, KeyCode::Enter);
            // One opened while it could still write.
            f.srv.set_user_read_only(ATTACHED, false);
            f.srv.set_attach_read_only(ATTACHED, false);
            f.run(ATTACHED, &["choose-buffer"]);
            f.read_only(how, ATTACHED);
            f.key(ATTACHED, KeyCode::Char('e'));
            // A message the list itself shows.
            f.run(ATTACHED, &["list-keys", "-1"]);
            assert!(f.srv.messages.is_empty(), "{:?}", f.srv.messages);
        }
    }
}

#[test]
fn what_a_read_only_command_client_is_told_as_it_attaches_is_not_logged() {
    for read_only in [false, true] {
        let mut f = fixture();
        add_client(&mut f.srv, 4, true);
        if read_only {
            f.read_only(ReadOnly::User, 4);
        }
        f.srv.messages.clear();
        let argv = [
            "attach-session",
            "-t",
            "a",
            ";",
            "has-session",
            "-t",
            "nosuch",
        ];
        let argv = argv.map(str::to_owned).to_vec();
        f.srv.handle_event(Event::Msg(4, ClientMsg::Command(argv)));
        assert!(f.srv.clients[&4].att.is_some());
        assert_eq!(f.srv.messages.is_empty(), read_only, "{:?}", f.srv.messages);
    }
}

#[test]
fn a_connection_that_was_never_taken_logs_nothing() {
    let mut f = fixture();
    f.srv.messages.clear();
    f.srv
        .handle_event(Event::Msg(99, ClientMsg::LockFailed("locked".into())));
    assert!(f.srv.messages.is_empty());
}

#[test]
fn an_alert_is_logged_once_whoever_watches_its_session() {
    // Nobody, a read-only client, two writers.
    for watchers in [0, 1, 2] {
        let mut f = fixture();
        f.write(&["set-option", "-g", "visual-bell", "on"]);
        let session = if watchers == 0 { f.b } else { f.a };
        if watchers == 1 {
            f.read_only(ReadOnly::Attach, ATTACHED);
            f.srv.clients.remove(&WRITER);
        }
        let window = f.srv.sessions[&session].current_window().unwrap();
        f.srv.messages.clear();
        crate::alerts::raise(&mut f.srv, window, crate::alerts::Alert::Bell);
        assert_eq!(f.srv.messages.len(), 1, "{watchers}: {:?}", f.srv.messages);
    }
}

#[test]
fn a_message_the_owner_sends_a_read_only_client_is_logged() {
    let mut f = fixture();
    f.read_only(ReadOnly::Attach, ATTACHED);
    f.srv.messages.clear();
    f.write(&["display-message", "-c", "1", "to you"]);
    assert_eq!(f.srv.messages, ["to you"]);
}

#[test]
fn a_grouped_sessions_alert_is_logged_once() {
    let mut f = fixture();
    f.write(&["set-option", "-g", "visual-bell", "on"]);
    f.write(&["new-session", "-d", "-s", "grouped", "-t", "a"]);
    let window = f.srv.sessions[&f.a].current_window().unwrap();
    f.srv.messages.clear();
    crate::alerts::raise(&mut f.srv, window, crate::alerts::Alert::Bell);
    assert_eq!(f.srv.messages, ["Bell in current window"]);
}

#[test]
fn a_config_error_is_not_logged_again_as_it_is_shown() {
    let mut f = fixture();
    f.srv.config_error = Some("config error".into());
    add_client(&mut f.srv, 4, true);
    f.srv.messages.clear();
    f.srv.attach(4, f.a);
    assert!(f.srv.messages.is_empty(), "{:?}", f.srv.messages);
}

#[test]
fn a_waiting_list_made_read_only_logs_nothing() {
    let mut f = fixture();
    f.srv
        .run_bind(ATTACHED, "wait-for ch ; has-session -t nosuch", None);
    f.read_only(ReadOnly::User, ATTACHED);
    f.srv.messages.clear();
    f.write(&["wait-for", "-S", "ch"]);
    assert!(f.srv.messages.is_empty(), "{:?}", f.srv.messages);
}

#[test]
fn a_writers_waiting_list_logs_its_error_once_its_client_has_gone() {
    let mut f = fixture();
    f.srv
        .run_bind(ATTACHED, "wait-for ch ; has-session -t nosuch", None);
    f.srv.handle_event(Event::Disconnected(ATTACHED));
    f.srv.messages.clear();
    f.write(&["wait-for", "-S", "ch"]);
    assert_eq!(f.srv.messages.len(), 1, "{:?}", f.srv.messages);
}

#[test]
fn a_logged_message_holds_no_control_characters() {
    let mut f = fixture();
    f.srv.messages.clear();
    f.srv.log_message("a\x1b[1m\r\nb\tc\u{9b}d".into());
    assert_eq!(f.srv.messages[0], "a_[1m__b_c_d");
}

/// A fixture whose writer types slower than no `assume-paste-time`, with
/// `z` bound to set `@z`.
fn paste_fixture() -> Fixture {
    let mut f = fixture();
    f.write(&["set-option", "-g", "assume-paste-time", "60000"]);
    f.write(&["bind-key", "-n", "z", "set-option", "-g", "@z", "1"]);
    for s in f.srv.sessions.values_mut() {
        s.key_at = None;
    }
    f
}

#[test]
fn a_read_only_clients_keys_make_no_writers_key_pasted() {
    for how in BOTH {
        let mut f = paste_fixture();
        f.read_only(how, ATTACHED);
        f.key(ATTACHED, KeyCode::Char('x'));
        f.key(ATTACHED, KeyCode::Char('x'));
        assert!(f.srv.sessions[&f.a].key_at.is_none(), "{how:?}");
        // The first key of a burst is typed, so a second shows the state.
        f.key(WRITER, KeyCode::Char('x'));
        f.srv.sessions.get_mut(&f.a).unwrap().key_at = None;
        f.key(ATTACHED, KeyCode::Char('x'));
        f.key(WRITER, KeyCode::Char('z'));
        assert_eq!(option(&f, "@z"), Some("1"), "{how:?}");
    }
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> TermEvent {
    TermEvent::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn a_read_only_clients_mouse_and_moves_count_as_no_keys() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = paste_fixture();
        f.write(&["bind-key", "-n", "MouseDown1Pane", "list-sessions"]);
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        let down = mouse(MouseEventKind::Down(MouseButton::Left), 1, 5);
        input(&mut f.srv, ATTACHED, vec![down]);
        let clicked = f.srv.sessions[&f.a].key_at.is_some();
        f.run(ATTACHED, &["switch-client", "-t", "b"]);
        let moved = f.srv.sessions[&f.b].key_at.is_some();
        assert_eq!((clicked, moved), (how.is_none(), how.is_none()), "{how:?}");
    }
}

#[test]
fn switch_client_goes_back_to_root_and_the_default_table_unbound() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = fixture();
        f.write(&["unbind-key", "-a", "-T", "root"]);
        f.write(&["unbind-key", "-a", "-T", "prefix"]);
        f.write(&["set-option", "-t", "a", "key-table", "mine"]);
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        for table in ["root", "mine"] {
            let out = f.run(ATTACHED, &["switch-client", "-T", table]);
            assert_eq!(out.status, 0, "{how:?} {table}: {}", out.stderr);
        }
        for table in ["prefix", "other"] {
            let out = f.run(ATTACHED, &["switch-client", "-T", table]);
            assert_eq!(
                out.stderr,
                format!("table {table} doesn't exist"),
                "{how:?}"
            );
        }
    }
}

#[test]
fn an_owners_format_runs_its_job_after_a_read_only_lists_format() {
    let mut f = fixture();
    f.srv
        .run_bind(ATTACHED, "wait-for -E -F '#(echo waited)' @go", None);
    f.read_only(ReadOnly::User, ATTACHED);
    f.srv.queue_hook(
        "@go",
        crate::cmds::Ctx::default(),
        crate::hooks::HookScope::default(),
    );
    f.srv.run_pending_hooks();
    let vars = crate::vars::Vars::for_pane(&f.srv, None, Some(WRITER));
    tmxr_command::format::expand("#(echo after)", &vars);
    assert_eq!(f.srv.format_job_count(), 1);
}

fn menu(f: &mut Fixture, flags: &[&str]) {
    let mut argv = vec!["display-menu", "-c", "1"];
    argv.extend_from_slice(flags);
    argv.extend(["Item", "k", "set-option -g @menu 1"]);
    f.write(&argv);
    assert!(matches!(f.overlay(ATTACHED), Some(Overlay::Menu(_))));
}

#[test]
fn a_menu_item_chosen_by_key_has_the_choosers_authority() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = fixture();
        menu(&mut f, &[]);
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        f.key(ATTACHED, KeyCode::Char('k'));
        assert!(f.overlay(ATTACHED).is_none(), "{how:?}: chosen");
        assert_eq!(option(&f, "@menu"), how.is_none().then_some("1"), "{how:?}");
    }
}

#[test]
fn a_menu_item_chosen_by_mouse_has_the_choosers_authority() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = fixture();
        menu(&mut f, &["-M", "-x", "0", "-y", "10"]);
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        let Some(Overlay::Menu(m)) = f.overlay(ATTACHED) else {
            unreachable!("checked as it opened");
        };
        let area = m.rect(80, 24);
        for kind in [MouseEventKind::Moved, MouseEventKind::Up(MouseButton::Left)] {
            input(
                &mut f.srv,
                ATTACHED,
                vec![mouse(kind, area.x + 1, area.y + 1)],
            );
        }
        assert!(f.overlay(ATTACHED).is_none(), "{how:?}: chosen");
        assert_eq!(option(&f, "@menu"), how.is_none().then_some("1"), "{how:?}");
    }
}

#[test]
fn a_mouse_bind_has_the_clickers_authority() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = fixture();
        f.write(&[
            "bind-key",
            "-n",
            "MouseDown1Pane",
            "set-option",
            "-g",
            "@mouse",
            "1",
        ]);
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        let down = mouse(MouseEventKind::Down(MouseButton::Left), 1, 5);
        input(&mut f.srv, ATTACHED, vec![down]);
        assert_eq!(
            option(&f, "@mouse"),
            how.is_none().then_some("1"),
            "{how:?}"
        );
    }
}

#[test]
fn a_list_that_lifts_attach_r_still_copies_no_environment() {
    for line in [["switch-client", "-t", "b"], ["attach-session", "-t", "b"]] {
        let mut f = fixture();
        f.read_only(ReadOnly::Attach, ATTACHED);
        let before = f.srv.sessions[&f.b].env.clone();
        let mut argv = vec!["switch-client", "-r", ";"];
        argv.extend(line);
        let out = f.run(ATTACHED, &argv);
        assert_eq!(out.status, 0, "{line:?}: {}", out.stderr);
        assert!(!f.srv.clients[&ATTACHED].read_only(), "{line:?}: lifted");
        assert_eq!(f.srv.sessions[&f.b].env, before, "{line:?}");
    }
}

#[test]
fn a_read_only_client_may_close_a_popup_whose_program_has_exited() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&["display-popup", "-c", "1"]);
        let att = f.srv.clients.get_mut(&ATTACHED).unwrap().att.as_mut();
        assert!(matches!(att.unwrap().overlay, Some(Overlay::Popup(_))));
        f.read_only(how, ATTACHED);
        f.key(ATTACHED, KeyCode::Esc);
        assert!(f.overlay(ATTACHED).is_some(), "{how:?}: a running one");
        let att = f.srv.clients.get_mut(&ATTACHED).unwrap().att.as_mut();
        let Some(Overlay::Popup(popup)) = att.unwrap().overlay.as_mut() else {
            panic!("no popup");
        };
        popup.exited = true;
        f.key(ATTACHED, KeyCode::Esc);
        assert!(f.overlay(ATTACHED).is_none(), "{how:?}: an exited one");
    }
}

/// `server-access` names accounts, which these look up.
#[cfg(unix)]
mod accounts {
    use super::super::SHELL;
    use super::*;

    /// A fixture whose client `id` is `nobody`'s, allowed to write.
    fn nobody(id: crate::model::ClientId) -> Fixture {
        let mut f = fixture();
        let user = crate::access::lookup_user("nobody").unwrap();
        lock(&f.srv.acl).allow(user.clone(), "nobody".into(), true);
        f.srv.clients.get_mut(&id).unwrap().user = user;
        f
    }

    #[test]
    fn server_access_changes_the_clients_already_connected() {
        let mut f = nobody(ATTACHED);
        // `-r` and `-w` are `-a`'s too, which needs an open socket.
        f.write(&["server-access", "-r", "nobody"]);
        assert!(f.srv.clients[&ATTACHED].read_only());
        f.write(&["server-access", "-w", "nobody"]);
        assert!(!f.srv.clients[&ATTACHED].read_only());
    }

    #[test]
    fn a_denied_command_clients_waiting_list_is_read_only() {
        let mut f = nobody(SHELL);
        let argv = ["wait-for", "ch", ";", "set-option", "-g", "@late", "1"];
        let argv = argv.map(str::to_owned).to_vec();
        f.srv
            .handle_event(Event::Msg(SHELL, ClientMsg::Command(argv)));
        f.write(&["server-access", "-d", "nobody"]);
        assert!(!f.srv.clients.contains_key(&SHELL));
        f.write(&["wait-for", "-S", "ch"]);
        assert_eq!(option(&f, "@late"), None);
    }
}

#[test]
fn a_context_for_a_client_that_is_not_there_is_read_only() {
    let f = fixture();
    assert!(f.srv.ctx_of(99).authority.read_only());
    assert!(!f.srv.ctx_of(WRITER).authority.read_only());
}

/// As the popup's test, for the pane under the client.
#[cfg(unix)] // Windows' console echoes only while a program reads input.
#[test]
fn a_read_only_client_types_and_pastes_nothing_into_a_pane() {
    use std::sync::Arc;
    use std::time::Duration;

    use tmxr_term::{
        Pty,
        PtyEvent,
        SpawnSpec,
    };

    for how in BOTH {
        let mut f = fixture();
        let (tx, rx) = mpsc::channel();
        let spec = SpawnSpec {
            argv: vec!["/bin/sleep".into(), "30".into()],
            rows: 10,
            cols: 80,
            ..SpawnSpec::default()
        };
        let sink = Arc::new(move |ev| {
            let _ = tx.send(ev);
        });
        let pane = f.srv.active_pane_of_session(f.a).unwrap();
        f.srv.panes.get_mut(&pane).unwrap().pty =
            crate::pane_io::PaneIo::Direct(Pty::spawn(&spec, sink).unwrap());

        f.read_only(how, ATTACHED);
        f.key(ATTACHED, KeyCode::Char('Q'));
        input(
            &mut f.srv,
            ATTACHED,
            vec![TermEvent::Paste("PASTED".into())],
        );
        let writer = vec![TermEvent::Paste("writer".into())];
        input(&mut f.srv, WRITER, writer);

        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("writer") {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                PtyEvent::Output(bytes) => seen.extend(bytes),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(String::from_utf8_lossy(&seen), "writer", "{how:?}");
        let _ = f.srv.panes.get_mut(&pane).unwrap().pty.kill();
    }
}
