//! A command list's authority is the one it started with, and what a client
//! made read-only had under way ends.

use tmxr_proto::ClientMsg;
use ttyr::event::{
    Event as TermEvent,
    KeyCode,
    KeyEvent,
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
    SHELL,
    WRITER,
    fixture,
    hello,
    writer_view,
};
use crate::cmds::{
    Ctx,
    run_argv_list,
};
use crate::hooks::HookScope;
use crate::model::ClientId;
use crate::overlay::Overlay;
use crate::server::Event;
use crate::server::testing::{
    input,
    report,
    say_keyboard,
};

fn option<'a>(f: &'a Fixture, name: &str) -> Option<&'a str> {
    f.srv.cfg.options.get(name).map(String::as_str)
}

/// Client `id`'s bind runs `line`, jobs and all.
fn bind(f: &mut Fixture, id: ClientId, line: &str) {
    f.srv.run_bind(id, line, None);
}

#[test]
fn a_context_that_does_not_say_is_read_only() {
    let mut f = fixture();
    let argv = ["set-option", "-g", "@x", "1"].map(str::to_owned);
    let out = run_argv_list(&mut f.srv, &Ctx::default(), &argv);
    assert_ne!(out.status, 0);
    assert_eq!(option(&f, "@x"), None);
}

#[test]
fn the_rest_of_a_read_only_list_stays_read_only_once_its_client_detached() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        let out = f.run(
            ATTACHED,
            &[
                "detach-client",
                ";",
                "display-message",
                "-p",
                "#(echo x)",
                ";",
                "set-option",
                "-g",
                "@late",
                "1",
            ],
        );
        assert_ne!(out.status, 0, "{how:?}");
        assert_eq!(f.srv.format_job_count(), 0, "{how:?}");
        assert_eq!(option(&f, "@late"), None, "{how:?}");
    }
}

#[test]
fn a_writers_list_goes_on_once_its_client_detached() {
    let mut f = fixture();
    let out = f.run(ATTACHED, &["detach-client", ";", "set", "-g", "@late", "1"]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(option(&f, "@late"), Some("1"));
}

#[test]
fn a_client_made_read_only_while_its_list_waits_is_read_only_from_then_on() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        for gone in [false, true] {
            let mut f = fixture();
            bind(&mut f, ATTACHED, "wait-for ch ; set -g @late 1");
            if let Some(how) = how {
                f.read_only(how, ATTACHED);
            }
            if gone {
                f.srv.handle_event(Event::Disconnected(ATTACHED));
            }
            f.write(&["wait-for", "-S", "ch"]);
            let want = how.is_none().then_some("1");
            assert_eq!(option(&f, "@late"), want, "{how:?} gone: {gone}");
        }
    }
}

#[test]
fn a_list_started_read_only_stays_so_when_the_flag_is_lifted() {
    let mut f = fixture();
    f.read_only(ReadOnly::Attach, ATTACHED);
    f.run(ATTACHED, &["choose-tree", "set -g @picked 1"]);
    f.srv.set_attach_read_only(ATTACHED, false);
    f.key(ATTACHED, KeyCode::Enter);
    assert!(f.overlay(ATTACHED).is_none(), "the row was picked");
    assert_eq!(option(&f, "@picked"), None);
    // What it starts from now on is a writer's.
    f.run(ATTACHED, &["choose-tree", "set -g @picked 1"]);
    f.key(ATTACHED, KeyCode::Enter);
    assert_eq!(option(&f, "@picked"), Some("1"));
}

#[test]
fn what_a_list_started_read_only_causes_is_not_logged_once_the_flag_is_lifted() {
    for line in [
        "switch-client -r ; has-session -t nosuch",
        "switch-client -r ; detach-client ; display-message -p printed",
    ] {
        let mut f = fixture();
        f.read_only(ReadOnly::Attach, ATTACHED);
        f.srv.messages.clear();
        f.srv.run_bind(ATTACHED, line, None);
        assert!(!f.srv.client_read_only(ATTACHED), "{line}");
        assert!(f.srv.messages.is_empty(), "{line}: {:?}", f.srv.messages);
    }
    // A picker's template is the list that opened it.
    let mut f = fixture();
    f.read_only(ReadOnly::Attach, ATTACHED);
    f.run(ATTACHED, &["choose-tree", "has-session -t nosuch"]);
    f.srv.set_attach_read_only(ATTACHED, false);
    f.srv.messages.clear();
    f.key(ATTACHED, KeyCode::Enter);
    assert!(f.overlay(ATTACHED).is_none(), "the row was picked");
    assert!(f.srv.messages.is_empty(), "{:?}", f.srv.messages);
}

#[test]
fn what_a_list_started_read_only_prints_stays_off_the_pane_once_the_flag_is_lifted() {
    // Several lines, then one.
    for line in [
        "switch-client -r ; list-sessions",
        "switch-client -r ; display-message -p printed",
    ] {
        let mut f = fixture();
        f.read_only(ReadOnly::Attach, ATTACHED);
        let pane = f.srv.active_pane_of_session(f.a).unwrap();
        bind(&mut f, ATTACHED, line);
        assert!(!f.srv.client_read_only(ATTACHED), "{line}");
        assert!(f.srv.panes[&pane].copy.is_none(), "{line}");
        if line.ends_with("list-sessions") {
            let listed = matches!(
                f.overlay(ATTACHED),
                Some(Overlay::Text { lines, .. }) if lines.len() == 2
            );
            assert!(listed, "{line}");
        } else {
            let att = f.srv.clients[&ATTACHED].att.as_ref().unwrap();
            let shown = att.message.as_ref().map(|(m, _)| m.as_str());
            assert_eq!(shown, Some("printed"), "{line}");
        }
    }
}

#[cfg(unix)] // Looks up a Unix account's name.
#[test]
fn a_client_denied_access_while_its_list_waits_is_read_only() {
    let mut f = fixture();
    let user = crate::access::lookup_user("nobody").unwrap();
    crate::access::lock(&f.srv.acl).allow(user.clone(), "nobody".into(), true);
    f.srv.clients.get_mut(&ATTACHED).unwrap().user = user;
    bind(&mut f, ATTACHED, "wait-for ch ; set -g @late 1");
    f.write(&["server-access", "-d", "nobody"]);
    f.write(&["wait-for", "-S", "ch"]);
    assert_eq!(option(&f, "@late"), None);
}

#[test]
fn a_waiting_events_format_runs_no_job_once_its_client_is_read_only() {
    for demote in [false, true] {
        let mut f = fixture();
        bind(&mut f, ATTACHED, "wait-for -E -F '#(echo waited)' @go");
        if demote {
            f.read_only(ReadOnly::User, ATTACHED);
        }
        f.srv.stop_format_jobs();
        f.srv
            .queue_hook("@go", Ctx::default(), HookScope::default());
        f.srv.run_pending_hooks();
        assert_eq!(f.srv.format_job_count() == 0, demote);
    }
}

#[test]
fn a_hooks_list_stays_the_owners_past_a_wait() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&[
            "set-hook",
            "-g",
            "after-list-panes",
            "set -g @one 1 ; wait-for ch ; set -g @two 1",
        ]);
        f.srv.run_pending_hooks();
        f.read_only(how, ATTACHED);
        f.run(ATTACHED, &["list-panes"]);
        f.srv.run_pending_hooks();
        f.write(&["wait-for", "-S", "ch"]);
        assert_eq!(option(&f, "@one"), Some("1"), "{how:?}");
        assert_eq!(option(&f, "@two"), Some("1"), "{how:?}");
    }
}

#[test]
fn a_terminal_name_holding_anything_else_is_not_given() {
    let mut f = fixture();
    let mut greeting = hello(true);
    let terminal = greeting.terminal.as_mut().unwrap();
    terminal.tty = "/dev/pts/1 text".into();
    terminal.term = "xterm;text".into();
    f.srv
        .handle_event(Event::Msg(ATTACHED, ClientMsg::Hello(greeting)));
    let out = f.run(
        ATTACHED,
        &["display-message", "-p", "[#{client_tty}#{client_termname}]"],
    );
    assert_eq!(out.stdout, "[]\n");
}

#[test]
fn switch_client_takes_only_a_key_table_that_exists() {
    for how in [None, Some(ReadOnly::User), Some(ReadOnly::Attach)] {
        let mut f = fixture();
        if let Some(how) = how {
            f.read_only(how, ATTACHED);
        }
        let out = f.run(ATTACHED, &["switch-client", "-T", "a b"]);
        assert_eq!(out.stderr, "table a b doesn't exist", "{how:?}");
        let out = f.run(ATTACHED, &["switch-client", "-T", "prefix"]);
        assert_eq!(out.status, 0, "{how:?}: {}", out.stderr);
    }
}

#[test]
fn a_read_only_clients_output_shows_on_its_own_screen() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        let pane = f.srv.active_pane_of_session(f.a).unwrap();
        bind(&mut f, ATTACHED, "display-message -p shown");
        assert!(f.srv.panes[&pane].copy.is_none(), "{how:?}");
        let att = f.srv.clients[&ATTACHED].att.as_ref().unwrap();
        let shown = att.message.as_ref().map(|(m, _)| m.as_str());
        assert_eq!(shown, Some("shown"), "{how:?}");
    }
}

/// Every read-only command, as it is run bare from a shell while the writer
/// is the one client attached.
#[test]
fn no_read_only_command_picks_another_client_to_act_on() {
    for how in BOTH {
        for name in super::super::READ_ONLY {
            let mut f = fixture();
            f.srv.clients.get_mut(&ATTACHED).unwrap().att = None;
            f.read_only(how, SHELL);
            let before = writer_view(&f);
            f.run(SHELL, &[name]);
            assert_eq!(writer_view(&f), before, "{how:?} {name}");
        }
    }
}

#[test]
fn a_read_only_clients_environment_goes_into_no_session() {
    // A writer switching it, and an owner's hook moving it or attaching.
    for hook in [
        None,
        Some("switch-client -t b"),
        Some("attach-session -t b"),
    ] {
        for how in BOTH {
            let mut f = fixture();
            f.srv.clients.get_mut(&WRITER).unwrap().att = None;
            if let Some(hook) = hook {
                f.write(&["set-hook", "-g", "after-list-panes", hook]);
                f.srv.run_pending_hooks();
            }
            f.read_only(how, ATTACHED);
            let before = f.srv.sessions[&f.b].env.clone();
            if hook.is_some() {
                f.run(ATTACHED, &["list-panes"]);
                f.srv.run_pending_hooks();
            } else {
                f.write(&["switch-client", "-c", "1", "-t", "b"]);
            }
            let att = f.srv.clients[&ATTACHED].att.as_ref().unwrap();
            assert_eq!(att.session, f.b, "{how:?} {hook:?}: moved");
            assert_eq!(f.srv.sessions[&f.b].env, before, "{how:?} {hook:?}");
        }
    }
}

#[test]
fn a_hooks_new_session_takes_nothing_of_a_read_only_clients() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&[
            "set-hook",
            "-g",
            "after-list-panes",
            "new-session -d -s hooked",
        ]);
        f.srv.run_pending_hooks();
        f.read_only(how, SHELL);
        let dir = tempfile::tempdir().unwrap();
        let mut greeting = hello(false);
        greeting.cwd = dir.path().to_string_lossy().into_owned();
        f.srv.clients.get_mut(&SHELL).unwrap().hello = Some(greeting);
        f.srv.handle_event(Event::Msg(
            SHELL,
            ClientMsg::Command(vec!["list-panes".into()]),
        ));
        f.srv.run_pending_hooks();
        let session = f
            .srv
            .sessions
            .values()
            .find(|s| s.name == "hooked")
            .expect("the hook made it");
        assert_ne!(session.cwd, dir.path(), "{how:?}");
        assert_eq!(session.env.lookup("SSH_AUTH_SOCK"), None, "{how:?}");
    }
}

fn mouse(kind: MouseEventKind, column: u16) -> TermEvent {
    TermEvent::Mouse(MouseEvent {
        kind,
        column,
        row: 5,
        modifiers: KeyModifiers::NONE,
    })
}

/// A border drag by the attached client, under way: the pane left of it and
/// the border's column.
fn dragging(f: &mut Fixture) -> (u32, u16) {
    f.write(&["split-window", "-h", "-t", "a:0"]);
    f.write(&["set-option", "-g", "mouse", "on"]);
    let window = f.srv.sessions[&f.a].current_window().unwrap();
    let pane = f.srv.windows[&window].panes()[0];
    let border = f.srv.panes[&pane].rect.w;
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
    ] {
        input(&mut f.srv, ATTACHED, vec![mouse(kind, border)]);
    }
    assert!(
        f.srv.clients[&ATTACHED]
            .att
            .as_ref()
            .unwrap()
            .drag
            .is_some()
    );
    (pane, border)
}

#[test]
fn a_client_made_read_only_drags_no_further() {
    for how in BOTH {
        let mut f = fixture();
        let (pane, border) = dragging(&mut f);
        f.read_only(how, ATTACHED);
        let att = f.srv.clients[&ATTACHED].att.as_ref().unwrap();
        assert!(att.drag.is_none(), "{how:?}");
        input(
            &mut f.srv,
            ATTACHED,
            vec![mouse(MouseEventKind::Drag(MouseButton::Left), border - 10)],
        );
        assert_eq!(f.srv.panes[&pane].rect.w, border, "{how:?}");
    }
}

#[test]
fn a_drag_left_over_on_a_read_only_client_moves_nothing() {
    for how in BOTH {
        let mut f = fixture();
        let (pane, border) = dragging(&mut f);
        let drag = f.srv.clients[&ATTACHED].att.as_ref().unwrap().drag;
        f.read_only(how, ATTACHED);
        let att = f.srv.clients.get_mut(&ATTACHED).unwrap().att.as_mut();
        att.unwrap().drag = drag;
        input(
            &mut f.srv,
            ATTACHED,
            vec![mouse(MouseEventKind::Drag(MouseButton::Left), border - 10)],
        );
        assert_eq!(f.srv.panes[&pane].rect.w, border, "{how:?}");
    }
}

#[test]
fn a_client_made_read_only_has_its_held_keys_released() {
    for how in BOTH {
        let mut f = fixture();
        f.srv.cfg.kitty_keys = true;
        say_keyboard(&mut f.srv, report(true, None));
        let att = f.srv.clients.get_mut(&ATTACHED).unwrap().att.as_mut();
        att.unwrap().keyboard_flags = Some(tmxr_term::encode::KITTY_REPORT_EVENTS);
        let key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        input(&mut f.srv, ATTACHED, vec![TermEvent::Key(key)]);
        let held = |f: &Fixture| f.srv.clients[&ATTACHED].att.as_ref().unwrap().held.len();
        assert_eq!(held(&f), 1, "{how:?}");
        f.read_only(how, ATTACHED);
        assert_eq!(held(&f), 0, "{how:?}");
    }
}

#[test]
fn a_hooks_new_session_takes_no_attached_read_only_clients_environment() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&[
            "set-hook",
            "-g",
            "after-list-panes",
            "new-session -d -s hooked",
        ]);
        f.srv.run_pending_hooks();
        f.read_only(how, ATTACHED);
        bind(&mut f, ATTACHED, "list-panes");
        f.srv.run_pending_hooks();
        let session = f
            .srv
            .sessions
            .values()
            .find(|s| s.name == "hooked")
            .expect("the hook made it");
        assert_eq!(session.env.lookup("SSH_AUTH_SOCK"), None, "{how:?}");
    }
}
