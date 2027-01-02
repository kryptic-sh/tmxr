use tmxr_proto::{
    Hello,
    TerminalInfo,
};
use ttyr::event::{
    KeyCode,
    KeyEvent,
    KeyModifiers,
};

mod authority;
mod desktop;
mod guards;

use crate::cmds::{
    Ctx,
    Outcome,
    run_argv_list,
};
use crate::model::{
    ClientId,
    Environment,
    SessionId,
};
use crate::overlay::Overlay;
use crate::server::{
    Client,
    Server,
};

#[test]
fn a_read_only_client_captures_only_to_look() {
    let may = |line: &str| {
        let argv: Vec<String> = line.split(' ').map(str::to_owned).collect();
        super::read_only_may_run(&tmxr_command::parse(&argv).unwrap())
    };
    assert!(may("capture-pane -p"));
    assert!(!may("capture-pane"));
    assert!(may("list-panes"));
    assert!(!may("kill-server"));
}

#[test]
fn read_only_names_are_commands() {
    for name in super::READ_ONLY {
        assert!(
            tmxr_command::lookup(name).is_ok_and(|c| c.name == *name),
            "{name} is not a command name"
        );
    }
}

#[test]
fn a_read_only_client_is_shown_no_environment() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&["set-environment", "-g", "TMXR_TEST_NAME", "value"]);
        f.write(&["show-environment", "-g"]);
        f.read_only(how, ATTACHED);
        for argv in [
            &["show-environment", "-g"][..],
            &["show-environment", "-g", "TMXR_TEST_NAME"],
            &["showenv"],
        ] {
            let out = f.run(ATTACHED, argv);
            assert_ne!(out.status, 0, "{how:?} {argv:?}");
            assert_eq!(out.stdout, "", "{how:?} {argv:?}");
        }
    }
}

/// The two ways a client is read-only.
#[derive(Debug, Clone, Copy)]
enum ReadOnly {
    /// `server-access -r`.
    User,
    /// `attach -r`.
    Attach,
}

const BOTH: [ReadOnly; 2] = [ReadOnly::User, ReadOnly::Attach];

/// Client 1 attached to session `a`, which has two windows (the first
/// current); client 2, a writer, attached to it too; session `b`; and
/// client 3, a command client.
struct Fixture {
    srv: Server,
    a: SessionId,
    b: SessionId,
}

const ATTACHED: ClientId = 1;
const WRITER: ClientId = 2;
const SHELL: ClientId = 3;

fn hello(attaches: bool) -> Hello {
    Hello {
        protocol: tmxr_proto::PROTOCOL_VERSION,
        version: String::new(),
        cwd: String::new(),
        pid: 0,
        env: vec![("SSH_AUTH_SOCK".into(), "viewer".into())],
        terminal: attaches.then(|| TerminalInfo {
            cols: 80,
            rows: 24,
            xpixel: 0,
            ypixel: 0,
            term: "xterm-256color".into(),
            job_control: true,
            tty: String::new(),
            colour_answers: false,
        }),
    }
}

fn add_client(srv: &mut Server, id: ClientId, attaches: bool) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1024);
    // Kept open: nothing here reads what a client is sent.
    std::mem::forget(rx);
    srv.clients.insert(
        id,
        Client {
            id,
            tx,
            hello: Some(hello(attaches)),
            att: None,
            user: String::new(),
            rights: crate::rights::Rights::default(),
            ignore_size: false,
            no_detach_on_destroy: false,
            stdin: crate::server::ClientStdin::default(),
            created: std::time::SystemTime::now(),
            terminal_colours: (None, None),
            theme: None,
            colours_asked: None,
            control: false,
        },
    );
}

fn fixture() -> Fixture {
    let (mut srv, _rx) = crate::server::testing::with_client(None);
    for id in [ATTACHED, WRITER] {
        add_client(&mut srv, id, true);
    }
    add_client(&mut srv, SHELL, false);
    let mut session = |name: &str| {
        srv.new_session(
            Some(name.into()),
            std::env::temp_dir(),
            Environment::default(),
            None,
            None,
            (80, 23),
        )
        .unwrap()
    };
    let (a, b) = (session("a"), session("b"));
    srv.attach(ATTACHED, a);
    srv.attach(WRITER, a);
    let mut f = Fixture { srv, a, b };
    f.write(&["new-window", "-d", "-t", "a:1"]);
    f
}

impl Fixture {
    fn read_only(&mut self, how: ReadOnly, id: ClientId) {
        match how {
            ReadOnly::User => self.srv.set_user_read_only(id, true),
            ReadOnly::Attach => self.srv.set_attach_read_only(id, true),
        }
    }

    /// Run `argv` as client `id`, as its command line or a bind of its
    /// would.
    fn run(&mut self, id: ClientId, argv: &[&str]) -> Outcome {
        let attached = self.srv.clients[&id].att.as_ref();
        let pane = attached.and_then(|a| self.srv.active_pane_of_session(a.session));
        let ctx = Ctx {
            pane,
            env: self.srv.clients[&id].hello.as_ref().unwrap().env.clone(),
            ..self.srv.ctx_of(id)
        };
        let argv: Vec<String> = argv.iter().map(|&s| s.to_owned()).collect();
        run_argv_list(&mut self.srv, &ctx, &argv)
    }

    /// `argv` run by the writer, which must succeed.
    fn write(&mut self, argv: &[&str]) {
        let out = self.run(WRITER, argv);
        assert_eq!(out.status, 0, "{argv:?}: {}", out.stderr);
    }

    fn key(&mut self, id: ClientId, code: KeyCode) {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        self.srv.client_key(id, key, false);
    }

    fn overlay(&self, id: ClientId) -> Option<&Overlay> {
        self.srv.clients[&id].att.as_ref()?.overlay.as_ref()
    }
}

/// Command lines whose formats run a job, each by a different way in.
const JOB_LINES: &[&[&str]] = &[
    &["display-message", "-p", "#(echo message)"],
    &["display-message", "#(echo shown)"],
    &["display-message", "-p", "-F", "#(echo flag)"],
    &["display-message", "-p", "-t", "a:1", "#(echo target)"],
    &["display-message", "-p", "#{E:@job}"],
    &["display-message", "-p", "#{T:@job}"],
    &["display-message", "-p", "#{S:#(echo sessions)}"],
    &["display-message", "-p", "#{W:#{E:@job}}"],
    &["list-sessions", "-F", "#(echo list)"],
    &["list-sessions", "-f", "#(echo filter)"],
    &["list-windows", "-F", "#(echo list)"],
    &["list-panes", "-F", "#{E:@job}"],
    &["list-panes", "-f", "#(echo filter)"],
    &["list-clients", "-F", "#(echo list)"],
    &["show-hooks", "-g", "-F", "#(echo hooks)"],
    &["choose-tree", "-F", "#(echo tree)"],
    &["choose-tree", "-w", "-f", "#(echo filter)"],
];

fn job_fixture() -> Fixture {
    let mut f = fixture();
    f.write(&["set-option", "-g", "@job", "#(echo option)"]);
    f.write(&["set-hook", "-g", "after-kill-pane", "list-keys"]);
    f
}

#[test]
fn a_writers_command_formats_run_their_jobs() {
    let mut f = job_fixture();
    for line in JOB_LINES {
        f.srv.stop_format_jobs();
        f.run(ATTACHED, line);
        assert!(f.srv.format_job_count() > 0, "{line:?}");
    }
}

/// A buffer list's formats and `choose-tree`'s `-K` see variables only.
#[test]
fn buffer_lists_and_key_formats_run_no_jobs_for_anyone() {
    let mut f = fixture();
    f.write(&["set-buffer", "text"]);
    for line in [
        &["list-buffers", "-F", "#(echo list)"][..],
        &["list-buffers", "-f", "#(echo filter)"],
        &["choose-tree", "-s", "-K", "#(echo key)"],
    ] {
        f.run(ATTACHED, line);
        assert_eq!(f.srv.format_job_count(), 0, "{line:?}");
    }
}

#[test]
fn a_read_only_clients_command_formats_start_no_jobs() {
    for how in BOTH {
        let mut f = job_fixture();
        f.read_only(how, ATTACHED);
        f.read_only(how, SHELL);
        for line in JOB_LINES {
            for id in [ATTACHED, SHELL] {
                f.run(id, line);
                assert_eq!(f.srv.format_job_count(), 0, "{how:?} {id}: {line:?}");
            }
        }
    }
}

#[test]
fn an_owners_status_format_runs_its_job_for_a_read_only_client() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&["set-option", "-g", "status-right", "#(echo status)"]);
        f.read_only(how, ATTACHED);
        // Only the read-only client's screen is drawn.
        f.srv.clients.get_mut(&WRITER).unwrap().att = None;
        f.srv.stop_format_jobs();
        crate::server::testing::redraw(&mut f.srv);
        assert!(f.srv.format_job_count() > 0, "{how:?}");
    }
}

#[test]
fn a_hook_after_a_read_only_command_runs_the_owners_jobs() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&[
            "set-hook",
            "-g",
            "after-list-panes",
            "display-message -p '#(echo hook)'",
        ]);
        f.srv.run_pending_hooks();
        f.read_only(how, ATTACHED);
        f.run(ATTACHED, &["list-panes"]);
        f.srv.run_pending_hooks();
        assert!(f.srv.format_job_count() > 0, "{how:?}");
    }
}

#[test]
fn jobs_run_again_after_a_read_only_command_fails() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        for line in [
            &["display-message", "-t", "nosuch", "x"][..],
            &["kill-server"],
        ] {
            assert_ne!(f.run(ATTACHED, line).status, 0, "{line:?}");
            let vars = crate::vars::Vars::for_pane(&f.srv, None, Some(ATTACHED));
            tmxr_command::format::expand("#(echo after)", &vars);
            assert!(f.srv.format_job_count() > 0, "{how:?} {line:?}");
            f.srv.stop_format_jobs();
        }
    }
}

#[test]
fn a_read_only_client_writes_nothing_to_an_empty_pane() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&["split-window", "-d", "-t", "a:0", ""]);
        let pane = *f
            .srv
            .panes
            .iter()
            .find(|(_, p)| p.pty.is_empty())
            .unwrap()
            .0;
        let target = format!("%{pane}");
        f.read_only(how, SHELL);
        f.srv.clients.get_mut(&SHELL).unwrap().stdin =
            crate::server::ClientStdin::Held(b"injected".to_vec());
        let out = f.run(SHELL, &["display-message", "-p", "-I", "-t", &target]);
        assert_ne!(out.status, 0, "{how:?}");
        let screen = f.srv.panes[&pane].emu.screen().contents();
        assert!(!screen.contains("injected"), "{how:?}: {screen:?}");
    }
}

/// What the writer has: its session, overlay, message and flags.
fn writer_view(f: &Fixture) -> (SessionId, bool, bool, bool) {
    let c = &f.srv.clients[&WRITER];
    let att = c.att.as_ref().expect("the writer stays attached");
    (
        att.session,
        att.overlay.is_some(),
        att.message.is_some(),
        c.read_only(),
    )
}

#[test]
fn a_read_only_client_acts_on_no_other_client() {
    let writer = WRITER.to_string();
    let lines: &[&[&str]] = &[
        &["detach-client", "-t", &writer],
        &["detach-client", "-a"],
        &["detach-client", "-s", "a"],
        &["detach-client", "-t", &writer, "-E", "exit"],
        &["switch-client", "-c", &writer, "-t", "b"],
        &["switch-client", "-c", &writer, "-r"],
        &["switch-client", "-c", &writer, "-T", "prefix"],
        &["display-message", "-c", &writer, "hello"],
        &["attach-session", "-d", "-t", "a"],
        &["attach-session", "-x", "-t", "a"],
    ];
    for how in BOTH {
        for line in lines {
            let mut f = fixture();
            f.read_only(how, ATTACHED);
            let before = writer_view(&f);
            let out = f.run(ATTACHED, line);
            assert_ne!(out.status, 0, "{how:?}: {line:?}");
            assert_eq!(writer_view(&f), before, "{how:?}: {line:?}");
        }
    }
}

#[test]
fn a_read_only_command_client_shows_nothing_on_another_client() {
    let lines: &[&[&str]] = &[
        &["choose-tree"],
        &["choose-tree", "kill-server"],
        &["display-message", "hello"],
        &["switch-client", "-t", "b"],
        &["detach-client"],
        &["list-keys", "-1", "-N", "-P", "text"],
    ];
    for how in BOTH {
        for line in lines {
            let mut f = fixture();
            f.read_only(how, SHELL);
            // The writer is the client a command from a shell picks.
            f.srv.clients.get_mut(&ATTACHED).unwrap().att = None;
            let before = writer_view(&f);
            f.run(SHELL, line);
            assert_eq!(writer_view(&f), before, "{how:?}: {line:?}");
        }
    }
}

#[test]
fn a_read_only_client_acts_on_itself() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        let own = ATTACHED.to_string();
        for line in [
            &["switch-client", "-t", "b"][..],
            &["switch-client", "-t", "a:"],
            &["switch-client", "-c", &own, "-t", "a:0"],
            &["display-message", "hello"],
            &["choose-tree"],
            &["detach-client"],
        ] {
            let out = f.run(ATTACHED, line);
            assert_eq!(out.status, 0, "{how:?} {line:?}: {}", out.stderr);
        }
    }
}

fn current_window(f: &Fixture, session: SessionId) -> u32 {
    f.srv.sessions[&session].current
}

#[test]
fn a_read_only_client_changes_no_session() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        let (cwd, env) = (
            f.srv.sessions[&f.a].cwd.clone(),
            f.srv.sessions[&f.a].env.clone(),
        );
        for line in [
            &["switch-client", "-t", "a:1"][..],
            &["attach-session", "-t", "a:1"],
            &["attach-session", "-t", "a", "-c", "/"],
        ] {
            let out = f.run(ATTACHED, line);
            assert_ne!(out.status, 0, "{how:?}: {line:?}");
        }
        f.run(ATTACHED, &["attach-session", "-t", "a"]);
        f.run(ATTACHED, &["switch-client", "-t", "b"]);
        f.run(ATTACHED, &["switch-client", "-t", "a"]);
        assert_eq!(current_window(&f, f.a), 0, "{how:?}");
        assert_eq!(f.srv.sessions[&f.a].cwd, cwd, "{how:?}");
        assert_eq!(f.srv.sessions[&f.a].env, env, "{how:?}");
        assert_eq!(f.srv.sessions[&f.b].env, env, "{how:?}");
    }
}

#[test]
fn a_read_only_clients_pick_of_a_window_changes_no_session() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        f.run(ATTACHED, &["choose-tree", "-w"]);
        f.key(ATTACHED, KeyCode::Char('j'));
        f.key(ATTACHED, KeyCode::Enter);
        assert!(f.overlay(ATTACHED).is_none(), "{how:?}: the row was picked");
        assert_eq!(current_window(&f, f.a), 0, "{how:?}");
    }
}

#[test]
fn a_read_only_clients_keys_leave_a_panes_modes_as_they_were() {
    for how in BOTH {
        let mut f = fixture();
        f.read_only(how, ATTACHED);
        let pane = f.srv.active_pane_of_session(f.a).unwrap();
        f.srv.panes.get_mut(&pane).unwrap().clock = true;
        f.key(ATTACHED, KeyCode::Char('z'));
        assert!(f.srv.panes[&pane].clock, "{how:?}: the clock ended");
        f.srv.panes.get_mut(&pane).unwrap().clock = false;
        f.write(&["copy-mode"]);
        f.key(ATTACHED, KeyCode::Char('5'));
        let count = f.srv.panes[&pane].copy.as_ref().unwrap().count;
        assert_eq!(count, 0, "{how:?}");
    }
}

#[test]
fn a_read_only_client_starts_no_editor_and_records_no_prompt_history() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&["set-buffer", "text"]);
        f.read_only(how, ATTACHED);
        // Opened on the read-only client by a writer.
        f.srv.clients.get_mut(&WRITER).unwrap().att = None;
        let out = f.run(SHELL, &["choose-buffer"]);
        assert_eq!(out.status, 0, "{}", out.stderr);
        f.srv.cfg.session.default_shell = None;
        f.key(ATTACHED, KeyCode::Char('e'));
        assert!(
            !matches!(f.overlay(ATTACHED), Some(Overlay::Popup(_))),
            "{how:?}: an editor started"
        );
        let out = f.run(SHELL, &["command-prompt", "-t", "1"]);
        assert_eq!(out.status, 0, "{}", out.stderr);
        f.key(ATTACHED, KeyCode::Char('x'));
        f.key(ATTACHED, KeyCode::Enter);
        assert!(f.srv.prompt_history.is_empty(), "{how:?}");
    }
}

#[test]
fn a_read_only_clients_modifier_keys_reach_no_popup() {
    for how in BOTH {
        let mut f = fixture();
        f.write(&["display-popup", "-c", "1"]);
        assert!(crate::kitty::keys_to(&f.srv, ATTACHED).is_some());
        f.read_only(how, ATTACHED);
        assert!(crate::kitty::keys_to(&f.srv, ATTACHED).is_none(), "{how:?}");
    }
}

/// A popup on the read-only client takes neither its keys nor its pastes,
/// as the terminal's echo of what does arrive shows.
#[cfg(unix)] // Windows' console echoes only while a program reads input.
#[test]
fn a_read_only_client_types_and_pastes_nothing_into_a_popup() {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use ttyr::event::Event;

    use tmxr_term::{
        Pty,
        PtyEvent,
        SpawnSpec,
    };

    for (how, kitty) in BOTH.into_iter().flat_map(|how| [(how, false), (how, true)]) {
        let mut f = fixture();
        f.srv.cfg.kitty_keys = kitty;
        f.write(&["display-popup", "-c", "1"]);
        let (tx, rx) = mpsc::channel();
        let spec = SpawnSpec {
            argv: vec!["/bin/sleep".into(), "30".into()],
            rows: 10,
            cols: 80,
            ..SpawnSpec::default()
        };
        let pty = Pty::spawn(
            &spec,
            Arc::new(move |ev| {
                let _ = tx.send(ev);
            }),
        )
        .unwrap();
        let att = f
            .srv
            .clients
            .get_mut(&ATTACHED)
            .unwrap()
            .att
            .as_mut()
            .unwrap();
        let Some(Overlay::Popup(popup)) = att.overlay.as_mut() else {
            panic!("no popup");
        };
        popup.pty = pty;
        popup.exited = false;
        // The kitty flags that have a program told of releases.
        if kitty {
            popup.emu.process(b"\x1b[=11u");
        }

        f.read_only(how, ATTACHED);
        f.key(ATTACHED, KeyCode::Char('Q'));
        crate::server::testing::input(&mut f.srv, ATTACHED, vec![Event::Paste("PASTED".into())]);
        f.srv.set_user_read_only(ATTACHED, false);
        f.srv.set_attach_read_only(ATTACHED, false);
        crate::server::testing::input(&mut f.srv, ATTACHED, vec![Event::Paste("writer".into())]);

        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("writer") {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                PtyEvent::Output(bytes) => seen.extend(bytes),
                other => panic!("{other:?}"),
            }
        }
        // The writer's paste, and nothing before it: a key or its release
        // would be echoed in whichever form the flags give it.
        assert_eq!(String::from_utf8_lossy(&seen), "writer", "{how:?} {kitty}");
        if let Some(Overlay::Popup(popup)) = f.overlay_mut(ATTACHED) {
            let _ = popup.pty.kill();
        }
    }
}

#[cfg(unix)]
impl Fixture {
    fn overlay_mut(&mut self, id: ClientId) -> Option<&mut Overlay> {
        self.srv
            .clients
            .get_mut(&id)?
            .att
            .as_mut()?
            .overlay
            .as_mut()
    }
}
