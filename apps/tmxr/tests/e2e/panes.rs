use super::*;

#[test]
fn remain_on_exit_failed_monitor_bell_and_rename_format() {
    let t = Tmxr::new("winopts");
    t.run(&["new-session", "-d", "-s", "wo"]);
    t.run(&["set", "-g", "renumber-windows", "off"]);
    let show = |target: &str, f: &str| {
        t.run(&["display-message", "-p", "-t", target, f])
            .trim()
            .to_owned()
    };
    // automatic-rename-format is what a window is renamed to.
    t.run(&[
        "set",
        "-wg",
        "automatic-rename-format",
        "ar-#{window_index}",
    ]);
    t.wait_run(
        &["display-message", "-p", "-t", "wo:0", "#W"],
        "the window renamed",
        |o| o.trim() == "ar-0",
    );
    // remain-on-exit failed keeps only a pane whose program failed.
    t.run(&["set", "-g", "remain-on-exit", "failed"]);
    #[cfg(unix)]
    let (ok, fail) = (["/bin/sh", "-c", "exit 0"], ["/bin/sh", "-c", "exit 3"]);
    #[cfg(windows)]
    let (ok, fail) = (["cmd", "/c", "exit 0"], ["cmd", "/c", "exit 3"]);
    let mut new = vec!["new-window", "-d", "-t", "wo:1"];
    new.extend(ok);
    t.run(&new);
    let mut new = vec!["new-window", "-d", "-t", "wo:2"];
    new.extend(fail);
    t.run(&new);
    t.wait_run(
        &["list-windows", "-t", "wo", "-F", "#I #{pane_dead}"],
        "only the failed pane kept",
        |o| o == "0 0\n2 1\n",
    );
    // monitor-bell off: a bell flags nothing; on, it flags the window.
    #[cfg(unix)]
    let ring = ["/bin/sh", "-c", r"printf '\007rung'; sleep 30"];
    #[cfg(windows)]
    let ring = [
        "powershell.exe",
        "-NoProfile",
        "-Command",
        "[Console]::Out.Write([string][char]7 + 'rung'); Start-Sleep 30",
    ];
    t.run(&["set", "-g", "remain-on-exit", "off"]);
    t.run(&["set", "-wg", "monitor-bell", "off"]);
    let mut new = vec!["new-window", "-d", "-t", "wo:5"];
    new.extend(ring);
    t.run(&new);
    t.wait_run(&["capture-pane", "-p", "-t", "wo:5"], "rung", |o| {
        o.contains("rung")
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(show("wo:5", "#{window_bell_flag}"), "0");
    t.run(&["set", "-wg", "monitor-bell", "on"]);
    let mut again = vec!["new-window", "-d", "-t", "wo:6"];
    again.extend(ring);
    t.run(&again);
    t.wait_run(
        &["display-message", "-p", "-t", "wo:6", "#{window_bell_flag}"],
        "the bell flag",
        |o| o.trim() == "1",
    );
}

#[test]
fn default_command_is_what_a_new_pane_runs() {
    let t = Tmxr::new("defcmd");
    t.run(&["new-session", "-d", "-s", "dc"]);
    let (marked, other) = if cfg!(windows) {
        (
            "echo dc-marker& ping -n 100 127.0.0.1 >NUL",
            "echo given-cmd& ping -n 100 127.0.0.1 >NUL",
        )
    } else {
        (
            "echo dc-marker; exec sleep 100",
            "echo given-cmd; exec sleep 100",
        )
    };
    t.run(&["set", "-g", "default-command", marked]);
    let shows = |target: &str, text: &'static str| {
        t.wait_run(&["capture-pane", "-p", "-t", target], text, |o| {
            o.lines().any(|l| l.trim() == text)
        });
    };
    // A new window and a split run it; a command given wins.
    t.run(&["new-window", "-t", "dc:1"]);
    shows("dc:1", "dc-marker");
    t.run(&["split-window", "-t", "dc:1"]);
    shows("dc:1.1", "dc-marker");
    t.run(&["new-window", "-t", "dc:2", other]);
    shows("dc:2", "given-cmd");
}

/// A split whose program cannot start succeeds, spends its pane id, and
/// closes immediately when `remain-on-exit` is off (matching tmux).
#[test]
fn a_failed_split_spends_its_pane_id() {
    let t = Tmxr::new("failsplit");
    t.run(&["new-session", "-d", "-s", "fs"]);
    let failed = t.output(&[
        "split-window",
        "-t",
        "fs",
        "-P",
        "-F",
        "#{pane_id}:#{session_name}:#{window_index}.#{pane_index}",
        "no-such-program-xyz",
        "arg",
    ]);
    assert!(
        failed.status.success(),
        "the split should succeed and close the dead pane: {}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&failed.stdout).trim(),
        "%1:fs:0.1",
        "split-window -P should expand formats before closing the dead pane"
    );
    let new = t.run(&["split-window", "-d", "-t", "fs", "-P", "-F", "#{pane_id}"]);
    assert_eq!(new.trim(), "%2");
    let panes = t.run(&["list-panes", "-t", "fs", "-F", "#{pane_index}:#{pane_id}"]);
    assert_eq!(
        panes.split_whitespace().collect::<Vec<_>>(),
        ["0:%0", "1:%2"]
    );
}

/// With `remain-on-exit on`, a `split-window` whose program cannot start
/// succeeds and leaves the pane alive in the dead state with the error
/// message written to its screen.
#[test]
fn a_failed_split_remains_dead_under_remain_on_exit() {
    let t = Tmxr::new("failsplitdead");
    t.run(&["new-session", "-d", "-s", "fsd"]);
    t.run(&["set-option", "-w", "-t", "fsd", "remain-on-exit", "on"]);
    let split = t.output(&["split-window", "-t", "fsd", "no-such-program-xyz", "arg"]);
    assert!(
        split.status.success(),
        "the split should succeed: {}",
        String::from_utf8_lossy(&split.stderr)
    );
    let panes = t.run(&[
        "list-panes",
        "-t",
        "fsd",
        "-F",
        "#{pane_index}:#{pane_id}:#{pane_dead}:#{pane_dead_status}",
    ]);
    assert_eq!(
        panes.split_whitespace().collect::<Vec<_>>(),
        ["0:%0:0:", "1:%1:1:1"]
    );
    let captured = t.run(&["capture-pane", "-p", "-S", "-", "-t", "fsd.1"]);
    assert!(
        captured.contains("could not start pane") && captured.contains("Pane is dead"),
        "expected error and dead line in pane: {captured:?}"
    );
}

#[test]
fn panes_join_and_swap_across_windows() {
    let t = Tmxr::new("joinp");
    let pane_id = |t: &Tmxr, target: &str| {
        t.run(&["display-message", "-p", "-t", target, "#{pane_id}"])
            .trim()
            .to_owned()
    };
    let count = |t: &Tmxr, args: &[&str]| t.run(args).lines().count();
    t.run(&["new-session", "-d", "-s", "p", "-n", "w1"]);
    t.run(&["split-window", "-d", "-t", "p:w1"]);
    t.run(&["new-window", "-d", "-t", "p", "-n", "w2"]);
    let joined = pane_id(&t, "p:w2");
    assert!(joined.starts_with('%'), "{joined:?}");

    // Joining a window's only pane elsewhere closes that window.
    t.run(&["join-pane", "-d", "-h", "-s", "p:w2", "-t", "p:w1.0"]);
    assert_eq!(count(&t, &["list-windows", "-t", "p"]), 1);
    assert_eq!(count(&t, &["list-panes", "-t", "p:w1"]), 3);
    assert!(
        t.run(&["list-panes", "-t", "p:w1"]).contains(&joined),
        "{joined} not in w1"
    );

    // Swap a pane with one in another window.
    t.run(&["new-window", "-d", "-t", "p", "-n", "w3"]);
    let (lone, other) = (pane_id(&t, "p:w3"), pane_id(&t, "p:w1.1"));
    assert!(lone.starts_with('%') && other.starts_with('%') && lone != other);
    t.run(&["swap-pane", "-d", "-s", "p:w3", "-t", "p:w1.1"]);
    assert_eq!(pane_id(&t, "p:w3"), other);
    assert_eq!(pane_id(&t, "p:w1.1"), lone);
}

#[test]
fn respawn_pane_restarts_the_program_in_place() {
    let t = Tmxr::new("respawn");
    t.run(&["new-session", "-d", "-s", "r"]);
    t.run(&["split-window", "-d", "-t", "r"]);
    let id = t.run(&["display-message", "-p", "-t", "r.0", "#{pane_id}"]);
    assert!(id.starts_with('%'), "{id:?}");
    t.wait_prompt("r.0");
    t.run(&["send-keys", "-t", "r.0", "echo before-respawn", "Enter"]);
    t.wait_run(&["capture-pane", "-p", "-t", "r.0"], "marker", |o| {
        o.matches("before-respawn").count() >= 2
    });

    // Without -k the running program is left alone.
    t.run(&["respawn-pane", "-t", "r.0"]);
    assert!(
        t.run(&["capture-pane", "-p", "-t", "r.0"])
            .contains("before-respawn")
    );

    // With -k a fresh program starts in the same pane: same id, clean screen.
    t.run(&["respawn-pane", "-k", "-t", "r.0"]);
    t.wait_run(&["capture-pane", "-p", "-t", "r.0"], "fresh screen", |o| {
        !o.contains("before-respawn")
    });
    // The old program's exit arrives after the respawn and must not close
    // the new one.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        t.run(&["display-message", "-p", "-t", "r.0", "#{pane_id}"]),
        id
    );
    assert_eq!(t.run(&["list-panes", "-t", "r"]).lines().count(), 2);
}

#[test]
fn rotate_window_moves_panes_up_by_default_like_tmux() {
    let t = Tmxr::new("rotate");
    t.run(&["new-session", "-d", "-s", "r"]);
    t.run(&["split-window", "-d", "-t", "r"]);
    t.run(&["split-window", "-d", "-t", "r"]);
    let order = |t: &Tmxr| -> Vec<String> {
        t.run(&["list-panes", "-t", "r"])
            .lines()
            .filter_map(|l| l.split_whitespace().find(|w| w.starts_with('%')))
            .map(str::to_owned)
            .collect()
    };
    let before = order(&t);
    assert_eq!(before.len(), 3, "{before:?}");
    t.run(&["rotate-window", "-t", "r"]);
    assert_eq!(order(&t), [before[1].as_str(), &before[2], &before[0]]);
    t.run(&["rotate-window", "-D", "-t", "r"]);
    assert_eq!(order(&t), before);
}

#[test]
fn passthrough_is_forwarded_where_the_platform_allows() {
    let t = Tmxr::new("passthrough");
    // A program that wraps an OSC in tmux's passthrough DCS (every ESC inside
    // doubled), prints a marker after it, then waits.
    #[cfg(unix)]
    let program = [
        "/bin/sh",
        "-c",
        r"printf 'abc\033Ptmux;\033\033]1337;tmxr-pt-marker\007\033\\after-dcs'; sleep 30",
    ];
    #[cfg(windows)]
    let program = [
        "powershell.exe",
        "-NoProfile",
        "-Command",
        r"$e=[char]27; [Console]::Out.Write('abc'+$e+'Ptmux;'+$e+$e+']1337;tmxr-pt-marker'+[char]7+$e+'\'+'after-dcs'); Start-Sleep 30",
    ];
    let mut args = vec!["new", "-s", "pt"];
    args.extend(program);
    let s = t.attach(&args);
    // On every platform, output after the DCS still reaches the pane.
    s.wait_for("text after the DCS", |text| text.contains("after-dcs"));
    assert!(!s.text().contains("tmux;"), "{}", s.text());

    let forwarded = s.raw_text().contains("\x1b]1337;tmxr-pt-marker\x07");
    // On Windows passthrough needs Microsoft's ConPTY beside tmxr.exe (the
    // release ships it; CI's conpty job adds it): with it the payload is
    // forwarded, without it tmxr leaves passthrough alone and says so.
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_tmxr"));
    let bundled = bin.with_file_name("conpty.dll").is_file()
        && bin.with_file_name("OpenConsole.exe").is_file();
    if cfg!(windows) && !bundled {
        assert!(!forwarded);
        let messages = t.run(&["show-messages"]);
        assert!(messages.contains("allow-passthrough"), "{messages}");
    } else {
        assert!(forwarded, "payload not forwarded: {:?}", s.raw_text());
        // From the cell it was printed at, after "abc": row 1, column 4.
        assert!(
            s.raw_text()
                .contains("\x1b[1;4H\x1b]1337;tmxr-pt-marker\x07"),
            "not placed at the pane's cursor: {:?}",
            s.raw_text()
        );
    }
}

#[test]
fn select_layout_spread_evens_out_a_row_of_panes() {
    let t = Tmxr::new("spread");
    t.run(&["new-session", "-d", "-s", "sp", "-x", "100", "-y", "30"]);
    t.run(&["split-window", "-h", "-t", "sp"]);
    t.run(&["split-window", "-h", "-t", "sp"]);
    let widths = |t: &Tmxr| -> Vec<u16> {
        t.run(&["list-panes", "-t", "sp"])
            .lines()
            .filter_map(|l| l.split(['[', 'x']).nth(1)?.parse().ok())
            .collect()
    };
    let before = widths(&t);
    assert_eq!(before.len(), 3, "{before:?}");
    assert!(before[0] > before[2] + 10, "uneven first: {before:?}");
    t.run(&["select-layout", "-E", "-t", "sp"]);
    let after = widths(&t);
    let (min, max) = (after.iter().min().unwrap(), after.iter().max().unwrap());
    assert!(max - min <= 1, "{after:?}");
}

#[test]
fn marked_pane_is_the_default_source_of_join_pane() {
    let t = Tmxr::new("mark");
    t.run(&["new-session", "-d", "-s", "mk", "-n", "one"]);
    t.run(&["split-window", "-d", "-t", "mk:one"]);
    t.run(&["new-window", "-d", "-t", "mk", "-n", "two"]);
    let marked = t.run(&["display-message", "-p", "-t", "mk:one.1", "#{pane_id}"]);
    let marked = marked.trim();
    assert!(marked.starts_with('%'), "{marked:?}");

    // Mark a pane: its window shows the M flag.
    t.run(&["select-pane", "-m", "-t", "mk:one.1"]);
    let windows = t.run(&["list-windows", "-t", "mk"]);
    assert!(
        windows.lines().any(|l| l.starts_with("0: one*M (")),
        "{windows}"
    );
    assert_eq!(
        t.run(&["display-message", "-p", "-t", "mk:one.1", "#{pane_marked}"])
            .trim(),
        "1"
    );

    // join-pane without -s takes the marked pane.
    let out = t.output(&["join-pane", "-d", "-t", "mk:two"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(t.run(&["list-panes", "-t", "mk:two"]).contains(marked));
    assert_eq!(t.run(&["list-panes", "-t", "mk:one"]).lines().count(), 1);

    // -M clears it; then join-pane has no source.
    t.run(&["select-pane", "-M"]);
    assert!(!t.run(&["list-windows", "-t", "mk"]).contains('M'));
    assert!(!t.output(&["join-pane", "-t", "mk:one"]).status.success());
}

#[test]
fn remain_on_exit_keeps_a_dead_pane_until_respawned() {
    let t = Tmxr::new("remain");
    #[cfg(unix)]
    let (exits, lasts): (&[&str], &[&str]) = (&["/bin/sh", "-c", "exit 3"], &["/bin/sleep", "30"]);
    #[cfg(windows)]
    let (exits, lasts): (&[&str], &[&str]) = (
        &["cmd.exe", "/d", "/c", "exit 3"],
        &["ping.exe", "-n", "30", "127.0.0.1"],
    );
    t.run(&["new-session", "-d", "-s", "rm"]);
    t.run(&["set-option", "-g", "remain-on-exit", "on"]);
    let mut split = vec!["split-window", "-d", "-t", "rm"];
    split.extend(exits);
    t.run(&split);
    let dead = |t: &Tmxr| {
        t.run(&[
            "display-message",
            "-p",
            "-t",
            "rm.1",
            "#{pane_dead}:#{pane_dead_status}",
        ])
        .trim()
        .to_owned()
    };
    t.wait_run(
        &["display-message", "-p", "-t", "rm.1", "#{pane_dead}"],
        "pane dead",
        |o| o.trim() == "1",
    );
    assert_eq!(dead(&t), "1:3");
    assert_eq!(t.run(&["list-panes", "-t", "rm"]).lines().count(), 2);

    // A dead pane respawns without -k.
    let mut respawn = vec!["respawn-pane", "-t", "rm.1"];
    respawn.extend(lasts);
    let out = t.output(&respawn);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(dead(&t), "0:");
}

#[test]
fn pane_current_path_follows_the_shells_cd() {
    let t = Tmxr::new("cwd");
    let sub = t.dir.path().join("moved-here");
    std::fs::create_dir(&sub).unwrap();
    let s = t.attach(&["new", "-s", "cw"]);
    s.wait_for("status line", |text| text.contains("cw"));
    // cmd reports no directory itself, so on Windows this is read from the
    // shell's process (its PEB); on Unix from /proc or proc_pidinfo.
    let cd = if cfg!(windows) { "cd /d" } else { "cd" };
    s.send(format!("{cd} \"{}\"\r", sub.display()).as_bytes());
    let want = sub.canonicalize().unwrap();
    let in_sub = |what: &str| {
        t.wait_run(
            &["display-message", "-p", "-t", "cw", "#{pane_current_path}"],
            what,
            |o| std::path::Path::new(o.trim()).canonicalize().ok() == Some(want.clone()),
        );
    };
    in_sub("the new directory");
    // The tmux config's binds open new panes and windows there: prefix %
    // splits, prefix c makes a window, each started in the pane's directory.
    s.send(PREFIX);
    s.send(b"%");
    t.wait_run(&["list-panes", "-t", "cw"], "the split", |o| {
        o.lines().count() == 2
    });
    in_sub("the split pane in the directory");
    s.send(PREFIX);
    s.send(b"c");
    t.wait_run(
        &["display-message", "-p", "-t", "cw", "#{window_index}"],
        "the new window",
        |o| o.trim() == "1",
    );
    in_sub("the new window in the directory");
}

#[test]
fn panes_inherit_the_servers_path() {
    let t = Tmxr::new("path");
    let extra = t.dir.path().join("extra-bin");
    std::fs::create_dir(&extra).unwrap();
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(extra.clone()).chain(std::env::split_paths(&inherited)),
    )
    .unwrap();
    // The server starts with the extended PATH, as from a shell that set it.
    let started = tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
        .args(t.args(&["new-session", "-d", "-s", "pa"]))
        .envs(t.env())
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    // Only the start of PATH, so it fits on the screen.
    let echo = if cfg!(windows) {
        "echo %PATH:~0,200%"
    } else {
        "echo ${PATH%%:*}"
    };
    t.wait_prompt("pa");
    t.run(&["send-keys", "-t", "pa", echo, "Enter"]);
    let want = extra.display().to_string();
    t.wait_run(
        &["capture-pane", "-p", "-t", "pa"],
        "the pane's PATH",
        |o| o.lines().any(|l| l.starts_with(&want)),
    );
}

#[test]
fn select_pane_z_keeps_a_zoomed_window_zoomed() {
    let t = Tmxr::new("selz");
    t.run(&["new-session", "-d", "-s", "z"]);
    t.run(&["split-window", "-h", "-t", "z"]);
    let state = |t: &Tmxr| {
        t.run(&[
            "display-message",
            "-p",
            "-t",
            "z",
            "#{pane_index} #{window_zoomed_flag}",
        ])
        .trim()
        .to_owned()
    };
    t.run(&["resize-pane", "-Z", "-t", "z"]);
    assert_eq!(state(&t), "1 1");
    t.run(&["select-pane", "-Z", "-L", "-t", "z"]);
    assert_eq!(state(&t), "0 1", "moved and still zoomed");
    // Without -Z, selecting another pane unzooms, as in tmux.
    t.run(&["select-pane", "-R", "-t", "z"]);
    assert_eq!(state(&t), "1 0");
}

#[test]
fn tmux_commands_move_pane_previous_layout_show_window_options_start_server() {
    let t = Tmxr::new("aliases");
    // start: a server with no sessions, which `ls` reaches.
    let started = t.output(&["start"]);
    assert!(started.status.success(), "{started:?}");
    let ls = t.output(&["ls"]);
    assert!(ls.status.success(), "no server after start: {ls:?}");

    t.run(&["new-session", "-d", "-s", "m"]);
    t.run(&["new-window", "-d", "-t", "m"]);
    // movep: window 1's pane joins window 0, and window 1 goes.
    t.run(&["movep", "-s", "m:1.0", "-t", "m:0"]);
    assert_eq!(t.run(&["list-panes", "-t", "m:0"]).lines().count(), 2);
    assert_eq!(t.run(&["list-windows", "-t", "m"]).lines().count(), 1);

    // prevl undoes nextl: side by side, then stacked, then side by side.
    let geometry = |t: &Tmxr| t.run(&["list-panes", "-t", "m:0"]);
    t.run(&["select-layout", "-t", "m:0", "even-horizontal"]);
    let before = geometry(&t);
    t.run(&["nextl", "-t", "m:0"]);
    assert_ne!(geometry(&t), before, "nextl changed nothing");
    t.run(&["prevl", "-t", "m:0"]);
    assert_eq!(geometry(&t), before);

    let showw = t.run(&["showw", "-g"]);
    assert!(showw.contains("mode-keys"), "{showw}");
}

#[test]
fn pipe_pane_copies_output_to_a_command() {
    let t = Tmxr::new("pipepane");
    let log = t.dir.path().join("pane.log");
    #[cfg(unix)]
    let command = format!("cat >> '{}'", log.display());
    #[cfg(windows)]
    let command = format!(
        "$input | ForEach-Object {{ Add-Content -LiteralPath '{}' -Value $_ }}",
        log.display()
    );
    t.run(&["new-session", "-d", "-s", "pp"]);
    // The command is PowerShell, and shell commands run with default-shell.
    #[cfg(windows)]
    t.run(&["set-option", "-g", "default-shell", "powershell.exe"]);
    let piped = |t: &Tmxr| t.run(&["display-message", "-p", "-t", "pp", "#{pane_pipe}"]);
    t.run(&["pipep", "-t", "pp", &command]);
    assert_eq!(piped(&t).trim(), "1");
    t.wait_prompt("pp");
    t.run(&["send-keys", "-t", "pp", "echo @piped-text", "Enter"]);
    t.wait_run(&["capture-pane", "-p", "-t", "pp"], "the echo", |o| {
        o.lines().any(|l| l.trim_end() == "@piped-text")
    });
    // No command closes the pipe; the command then finishes its input.
    t.run(&["pipep", "-t", "pp"]);
    assert_eq!(piped(&t).trim(), "0");
    let deadline = Instant::now() + TIMEOUT;
    while !std::fs::read_to_string(&log).is_ok_and(|s| s.contains("@piped-text")) {
        assert!(
            Instant::now() < deadline,
            "the output never reached the log"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // -o toggles: it opens a pipe when none is open, and closes an open one.
    t.run(&["pipep", "-o", "-t", "pp", &command]);
    assert_eq!(piped(&t).trim(), "1");
    t.run(&["pipep", "-o", "-t", "pp", &command]);
    assert_eq!(piped(&t).trim(), "0");
}

#[test]
fn pipe_pane_input_types_the_commands_output() {
    let t = Tmxr::new("pipein");
    t.run(&["new-session", "-d", "-s", "pi"]);
    // The pipe's command prints a command line; the pane's shell runs it.
    t.run(&["pipe-pane", "-I", "-t", "pi", "echo echo from-the-pipe"]);
    t.wait_run(
        &["capture-pane", "-p", "-t", "pi"],
        "the typed command's output",
        |o| o.lines().any(|l| l.trim_end() == "from-the-pipe"),
    );
    assert_eq!(
        t.run(&["display-message", "-p", "-t", "pi", "#{pane_pipe}"])
            .trim(),
        "1"
    );
}

#[test]
fn splits_size_panes_as_tmux_does() {
    let t = Tmxr::new("splitsize");
    // Each as tmux 3.6 split the same 100x30 window.
    let cases: &[(&[&str], &str, &str)] = &[
        (&["-h"], "#{pane_left}+#{pane_width}", "0+50 51+49"),
        (&["-v"], "#{pane_top}+#{pane_height}", "0+15 16+14"),
        (&["-h", "-l", "30"], "#{pane_width}", "69 30"),
        (&["-h", "-b", "-l", "30"], "#{pane_width}", "30 69"),
    ];
    for (i, (flags, format, tmux)) in cases.iter().enumerate() {
        let name = format!("s{i}");
        t.run(&["new-session", "-d", "-s", &name, "-x", "100", "-y", "30"]);
        let mut split = vec!["split-window", "-t", name.as_str()];
        split.extend_from_slice(flags);
        t.run(&split);
        let got = t.run(&["list-panes", "-t", &name, "-F", format]);
        assert_eq!(
            got.split_whitespace().collect::<Vec<_>>().join(" "),
            *tmux,
            "{flags:?}"
        );
    }
}

/// `resize-pane -x` takes a percentage of the window up to 100, as tmux's;
/// one past it is an error, not an overflow that took the server down.
#[test]
fn resize_pane_takes_a_percentage_up_to_100() {
    let t = Tmxr::new("rspc");
    t.run(&["new-session", "-d", "-s", "s", "-x", "100", "-y", "30"]);
    t.run(&["split-window", "-h", "-t", "s"]);
    t.run(&["resize-pane", "-t", "s:0.0", "-x", "30%"]);
    let widths = || t.run(&["list-panes", "-t", "s", "-F", "#{pane_width}"]);
    // As tmux 3.6 (2026-10-29).
    assert_eq!(
        widths().split_whitespace().collect::<Vec<_>>(),
        ["30", "69"]
    );
    for big in ["101%", "4294967295%"] {
        let out = t.output(&["resize-pane", "-t", "s:0.0", "-x", big]);
        assert!(!out.status.success(), "{big}");
    }
    assert_eq!(
        widths().split_whitespace().collect::<Vec<_>>(),
        ["30", "69"]
    );
}

#[test]
fn scrollbars_size_panes_as_tmux_does() {
    let t = Tmxr::new("sbsize");
    t.run(&["new-session", "-d", "-s", "s", "-x", "100", "-y", "30"]);
    t.run(&["set-option", "-g", "pane-scrollbars", "on"]);
    t.run(&["split-window", "-h", "-t", "s"]);
    let panes = |t: &Tmxr| {
        t.run(&["list-panes", "-t", "s", "-F", "#{pane_left}+#{pane_width}"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    // Each as tmux 3.6 laid out the same window.
    assert_eq!(panes(&t), "0+49 51+48", "on, right");
    t.run(&["set-option", "-g", "pane-scrollbars-position", "left"]);
    assert_eq!(panes(&t), "1+49 52+48", "left");
    t.run(&[
        "set-option",
        "-g",
        "pane-scrollbars-style",
        "bg=black,fg=white,width=2,pad=1",
    ]);
    assert_eq!(panes(&t), "3+47 54+46", "width 2, pad 1");
    t.run(&["set-option", "-g", "pane-scrollbars", "modal"]);
    assert_eq!(panes(&t), "0+50 51+49", "modal, no mode");
    t.run(&["copy-mode", "-t", "s:0.0"]);
    assert_eq!(
        panes(&t),
        "0+50 51+49",
        "modal overlays the pane in copy mode (tmux 3.8)"
    );
    t.run(&["send-keys", "-t", "s:0.0", "-X", "cancel"]);
    assert_eq!(panes(&t), "0+50 51+49", "modal, copy mode left");
    t.run(&["set-option", "-g", "pane-scrollbars", "auto-hide"]);
    assert_eq!(panes(&t), "0+50 51+49", "auto-hide overlays the pane");
    // A bar wider than the window leaves each pane a column, and the
    // server up.
    t.run(&["set-option", "-g", "pane-scrollbars", "on"]);
    t.run(&[
        "set-option",
        "-g",
        "pane-scrollbars-style",
        "width=40000,pad=40000",
    ]);
    assert_eq!(panes(&t), "49+1 99+1", "huge, left");
    t.run(&["set-option", "-g", "pane-scrollbars-position", "right"]);
    assert_eq!(panes(&t), "0+1 51+1", "huge, right");
}

#[test]
fn a_scrollbar_draws_and_scrolls_with_the_mouse() {
    let t = Tmxr::new("sbmouse");
    let s = t.attach(&["new", "-s", "sb"]);
    s.wait_for("status line", |text| text.contains("sb"));
    s.wait_mouse(true);
    t.wait_prompt("sb");
    let fill = if cfg!(windows) {
        "for /l %i in (1,1,200) do @echo filler%i"
    } else {
        "seq -f filler%g 200"
    };
    t.run(&["send-keys", "-t", "sb", fill, "Enter"]);
    s.wait_for("the history", |text| text.contains("filler200"));
    t.run(&["set-option", "-g", "pane-scrollbars", "on"]);
    // The bar is the last column; its slider has the style's colours
    // swapped (fg=white,bg=black), down at the bottom of the history.
    let bar = COLS - 1;
    let slider_rows = |s: &Screen| -> Vec<u16> {
        (0..ROWS - 1)
            .filter(|&r| s.row_cells(r)[usize::from(bar)].2 == "Idx(7)")
            .collect()
    };
    s.wait_for("the bar", |_| !slider_rows(&s).is_empty());
    let slider = slider_rows(&s);
    assert!(slider[0] > 0, "the slider is not at the top: {slider:?}");
    assert_eq!(
        *slider.last().unwrap(),
        ROWS - 2,
        "the slider ends at the bottom"
    );
    assert_eq!(
        s.row_cells(0)[usize::from(bar)].2,
        "Idx(0)",
        "the bar above it"
    );
    // Above the slider: a page up, into copy mode.
    s.click(0, bar, 0);
    t.wait_run(
        &["display-message", "-p", "-t", "sb", "#{pane_in_mode}"],
        "copy mode",
        |o| o.trim() == "1",
    );
    // The slider dragged to the top: the start of the history.
    t.run(&[
        "bind-key",
        "-n",
        "MouseDragEnd1ScrollbarSlider",
        "set-option",
        "-g",
        "@seen",
        "slider",
    ]);
    let top = slider_rows(&s)[0];
    s.mouse(0, bar, top, false);
    s.mouse(32, bar, 0, false);
    s.mouse(0, bar, 0, true);
    s.wait_for("the top of the history", |text| {
        text.lines().any(|l| l.trim_end() == "filler1")
    });
    // Letting go ends the drag with tmux's key, on the slider.
    t.wait_run(&["show-options", "-gv", "@seen"], "the drag's end", |o| {
        o.trim() == "slider"
    });
}

#[test]
fn allow_set_title_off_keeps_programs_from_titling_panes() {
    let t = Tmxr::new("settitle");
    t.run(&["new-session", "-d", "-s", "st"]);
    // A program that titles its pane once the option has changed.
    #[cfg(unix)]
    let titler = [
        "/bin/sh",
        "-c",
        r"sleep 1; printf '\033]2;prog-title\007ready'; sleep 30",
    ];
    #[cfg(windows)]
    let titler = [
        "powershell.exe",
        "-NoProfile",
        "-Command",
        "Start-Sleep 1; [Console]::Out.Write([string][char]27 + ']2;prog-title' + [char]7 + 'ready'); Start-Sleep 30",
    ];
    let title = |t: &Tmxr, w: &str| {
        t.run(&["display-message", "-p", "-t", w, "#{pane_title}"])
            .trim()
            .to_owned()
    };
    // Off before the program starts, so its title cannot come first.
    t.run(&["set", "-g", "allow-set-title", "off"]);
    let mut new = vec!["new-window", "-d", "-t", "st:1"];
    new.extend(titler);
    t.run(&new);
    t.wait_run(
        &["capture-pane", "-p", "-t", "st:1"],
        "the program ran",
        |o| o.contains("ready"),
    );
    assert_ne!(title(&t, "st:1"), "prog-title", "off");
    // select-pane -T still titles it.
    t.run(&["select-pane", "-t", "st:1", "-T", "by-hand"]);
    assert_eq!(title(&t, "st:1"), "by-hand");
    // On, as by default, the program's title is taken.
    t.run(&["set", "-g", "allow-set-title", "on"]);
    let mut new = vec!["new-window", "-d", "-t", "st:2"];
    new.extend(titler);
    t.run(&new);
    t.wait_run(
        &["display-message", "-p", "-t", "st:2", "#{pane_title}"],
        "the program's title",
        |o| o.trim() == "prog-title",
    );
}

#[test]
fn split_window_i_shows_its_input_in_an_empty_pane() {
    let t = Tmxr::new("emptypane");
    t.run(&["new-session", "-d", "-s", "e"]);
    let out = t.output_with_stdin(&["split-window", "-I", "-t", "e"], b"first\nsecond\n");
    assert!(out.status.success(), "{out:?}");
    // Each newline starts a line, as in tmux's empty pane.
    t.wait_run(
        &["capture-pane", "-p", "-t", "e.1"],
        "the input shown",
        |o| o.starts_with("first\nsecond\n"),
    );
    // display-message -I shows more in it.
    let more = t.output_with_stdin(&["display-message", "-I", "-t", "e.1"], b"third\n");
    assert!(more.status.success(), "{more:?}");
    t.wait_run(
        &["capture-pane", "-p", "-t", "e.1"],
        "more input shown",
        |o| o.starts_with("first\nsecond\nthird\n"),
    );
    // Not in a pane running a program.
    let refused = t.output_with_stdin(&["display-message", "-I", "-t", "e.0"], b"x");
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("pane is not empty"),
        "{refused:?}"
    );
    // No program: no pid, not dead (nothing ended), and the cursor
    // hidden, as tmux 3.8's.
    let vars = t.run(&[
        "display",
        "-p",
        "-t",
        "e.1",
        "[#{pane_pid}] #{pane_dead} #{cursor_flag}",
    ]);
    assert_eq!(vars.trim(), "[] 0 0");
    // Typing goes nowhere.
    t.run(&["send-keys", "-t", "e.1", "typed", "Enter"]);
    std::thread::sleep(Duration::from_millis(200));
    let shown = t.run(&["capture-pane", "-p", "-t", "e.1"]);
    assert!(!shown.contains("typed"), "{shown}");
}

/// `#{pane_tty}` is the pane's terminal as the program in it sees it, as
/// tmux's; a ConPTY has no device name, so on Windows it is empty.
#[test]
fn pane_tty_is_the_terminal_the_program_sees() {
    let t = Tmxr::new("panetty");
    #[cfg(unix)]
    {
        t.run(&[
            "new-session",
            "-d",
            "-s",
            "pt",
            "echo TTY=$(tty); exec sleep 100",
        ]);
        let shown = t.wait_run(&["capture-pane", "-p", "-t", "pt"], "the tty", |o| {
            o.contains("TTY=/")
        });
        let tty = shown
            .lines()
            .find_map(|l| l.trim_end().strip_prefix("TTY="))
            .unwrap()
            .to_owned();
        let pane_tty = t.run(&["display-message", "-p", "-t", "pt", "#{pane_tty}"]);
        assert_eq!(pane_tty.trim(), tty);
    }
    #[cfg(windows)]
    {
        t.run(&["new-session", "-d", "-s", "pt"]);
        // Read once the pane is there: a ConPTY under load starts late.
        t.wait_run(
            &["display-message", "-p", "-t", "pt", "[#{pane_tty}]"],
            "an empty pane_tty",
            |o| o.trim() == "[]",
        );
    }
}

/// A pane given no command runs its shell as a login shell, as tmux's spawn
/// does: `-` and the shell's name as `argv[0]`, so it reads the user's login
/// files. A pane given a command runs it as it is. Unix only: Windows has no
/// login shells.
#[cfg(unix)]
#[test]
fn a_pane_without_a_command_runs_a_login_shell() {
    let t = Tmxr::new("login");
    t.run(&["new-session", "-d", "-s", "lg"]);
    // The harness's panes run the shell as their command; this one does not.
    t.run(&["set-option", "-g", "default-command", ""]);
    t.run(&["new-window", "-d", "-t", "lg:1"]);
    t.run(&["new-window", "-d", "-t", "lg:2", "sh"]);
    for (target, name) in [("lg:1", "[-sh]"), ("lg:2", "[sh]")] {
        t.wait_prompt(target);
        t.run(&["send-keys", "-t", target, r#"echo "[$0]""#, "Enter"]);
        t.wait_run(
            &["capture-pane", "-p", "-t", target],
            &format!("{target}'s shell named {name}"),
            |o| o.lines().any(|l| l.trim_end() == name),
        );
    }
}

#[test]
fn struck_blinking_and_hidden_text_reach_the_client() {
    let t = Tmxr::new("attrs");
    #[cfg(unix)]
    let program = [
        "/bin/sh",
        "-c",
        r"printf '\033[9mSTRUCK\033[29m \033[5mBLINKS\033[25m \033[8mHIDDEN\033[28m plain'; sleep 30",
    ];
    #[cfg(windows)]
    let program = [
        "powershell.exe",
        "-NoProfile",
        "-Command",
        r"$e=[char]27; [Console]::Out.Write($e+'[9mSTRUCK'+$e+'[29m '+$e+'[5mBLINKS'+$e+'[25m '+$e+'[8mHIDDEN'+$e+'[28m plain'); Start-Sleep 30",
    ];
    let mut args = vec!["new", "-s", "at"];
    args.extend(program);
    let s = t.attach(&args);
    s.wait_for("the text", |text| text.contains("plain"));
    // Each cell of `word` as the client's screen shows it: struck, blinking,
    // hidden.
    let flags = |word: &str| -> Vec<[bool; 3]> {
        let emu = s.emu.lock().unwrap();
        let screen = emu.screen();
        let len = word.chars().count();
        (0..ROWS)
            .find_map(|row| {
                let cells: Vec<_> = (0..COLS).filter_map(|col| screen.cell(row, col)).collect();
                cells.windows(len).find_map(|w| {
                    let text: String = w.iter().map(|c| c.contents()).collect();
                    (text == word).then(|| {
                        w.iter()
                            .map(|c| [c.strikethrough(), c.blink(), c.hidden()])
                            .collect()
                    })
                })
            })
            .unwrap_or_else(|| panic!("{word} not on screen:\n{}", s.text()))
    };
    assert_eq!(flags("STRUCK"), [[true, false, false]; 6]);
    assert_eq!(flags("BLINKS"), [[false, true, false]; 6]);
    assert_eq!(flags("HIDDEN"), [[false, false, true]; 6]);
    assert_eq!(flags("plain"), [[false, false, false]; 5]);
}

/// A program's synchronized output (`CSI ? 2026 h` … `l`, as Claude Code
/// and ratatui apps frame a redraw) reaches the terminal whole, as tmux 3.8
/// holds it: what it wrote after the `h` arrives with what it wrote before
/// the `l`, and a hold no `l` ends goes when its time runs out.
#[test]
fn a_synchronized_redraw_reaches_the_terminal_whole() {
    use tmxr_term::sync::SYNC_TIMEOUT;
    // Between the halves of a frame: well under a hold's time, so a slow
    // runner does not see the hold time out first.
    const APART: Duration = Duration::from_millis(400);
    const _: () = assert!(APART.as_millis() < SYNC_TIMEOUT.as_millis());
    let t = Tmxr::new("held");
    t.run(&["new-session", "-d", "-s", "held"]);
    let s = t.attach(&["attach", "-t", "held"]);
    s.wait_for("the status line", |text| text.contains("held"));
    // When the terminal was first sent `text`.
    let sent = |text: &str| {
        let deadline = Instant::now() + TIMEOUT;
        while !s.raw_text().contains(text) {
            assert!(Instant::now() < deadline, "{text} never sent");
            std::thread::sleep(Duration::from_millis(10));
        }
        Instant::now()
    };
    let argv = script_program(&t);
    let respawn = |steps: &str| {
        let env = script_env(steps);
        let mut respawn = vec!["respawn-pane", "-k", "-t", "held", "-e", &env];
        respawn.extend(argv.iter().map(String::as_str));
        t.run(&respawn);
    };
    respawn(&format!(
        r"print:\e[?2026hHELDONE|sleep:{}|print:HELDTWO\e[?2026l",
        APART.as_millis()
    ));
    let one = sent("HELDONE");
    let two = sent("HELDTWO");
    assert!(
        two.duration_since(one) < APART / 2,
        "the frame's halves came {:?} apart",
        two.duration_since(one)
    );
    let started = Instant::now();
    respawn(r"print:\e[?2026hHELDTHREE");
    let three = sent("HELDTHREE");
    // Let go when its time runs out: the server wakes for it.
    let held = three.duration_since(started);
    assert!(
        (SYNC_TIMEOUT..SYNC_TIMEOUT * 3).contains(&held),
        "a hold let go after {held:?}"
    );
}

/// With `pane-holders = true`, panes run inside detached `tmxr __holder`
/// processes: commands, `#{pane_current_command}`, `resize-pane`,
/// `respawn-pane`, and `kill-pane` all work, and holders exit cleanly with no
/// leftover holder sockets when panes and the server close.
#[test]
fn pane_holders_run_commands_resize_and_close_cleanly() {
    let t = Tmxr::new("holders");
    let cfg = format!(
        "pane-holders = true\npane-holder-timeout = 0\n{}",
        std::fs::read_to_string(&t.config).unwrap()
    );
    std::fs::write(&t.config, cfg).unwrap();

    t.run(&["new-session", "-d", "-s", "h"]);
    assert_eq!(t.run(&["show-options", "-sv", "pane-holders"]).trim(), "on");
    assert_eq!(
        t.run(&["show-options", "-sv", "pane-holder-timeout"])
            .trim(),
        "0"
    );

    t.wait_prompt("h:0.0");
    t.run(&["send-keys", "-t", "h:0.0", "echo holder-hello", "Enter"]);
    t.wait_run(
        &["capture-pane", "-p", "-t", "h:0.0"],
        "holder-hello",
        |o| o.lines().any(|l| l.trim() == "holder-hello"),
    );

    // PID-based process inspection works for holder-backed panes.
    let cmd = t
        .run(&[
            "display-message",
            "-p",
            "-t",
            "h:0.0",
            "#{pane_current_command}",
        ])
        .trim()
        .to_owned();
    assert!(!cmd.is_empty(), "pane_current_command should be populated");
    let pid: u32 = t
        .run(&["display-message", "-p", "-t", "h:0.0", "#{pane_pid}"])
        .trim()
        .parse()
        .expect("pane_pid should be a valid pid");
    assert!(pid > 0);

    // Split, resize, respawn in the same holder, and kill the split pane.
    t.run(&["split-window", "-h", "-t", "h:0.0"]);
    t.wait_prompt("h:0.1");
    t.run(&["resize-pane", "-t", "h:0.0", "-x", "30"]);
    let width: u16 = t
        .run(&["display-message", "-p", "-t", "h:0.0", "#{pane_width}"])
        .trim()
        .parse()
        .unwrap();
    assert_eq!(width, 30);

    #[cfg(unix)]
    let respawn_cmd = ["/bin/sh", "-c", "echo holder-respawned; exec sleep 30"];
    #[cfg(windows)]
    let respawn_cmd = [
        "cmd.exe",
        "/d",
        "/c",
        "echo holder-respawned& ping -n 30 127.0.0.1 >NUL",
    ];
    let mut respawn = vec!["respawn-pane", "-k", "-t", "h:0.1"];
    respawn.extend(respawn_cmd);
    t.run(&respawn);
    t.wait_run(
        &["capture-pane", "-p", "-t", "h:0.1"],
        "holder-respawned",
        |o| o.lines().any(|l| l.trim() == "holder-respawned"),
    );

    t.run(&["kill-pane", "-t", "h:0.1"]);
    let panes = t.run(&["list-panes", "-t", "h", "-F", "#{pane_id}"]);
    assert_eq!(panes.lines().count(), 1, "expected 1 pane left:\n{panes}");

    t.run(&["kill-server"]);

    // Verify all holder sockets in this test's private directory are gone.
    #[cfg(unix)]
    {
        let sock_root = t.dir.path().join("sock");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let leftover: Vec<_> = std::fs::read_dir(&sock_root)
                .into_iter()
                .flatten()
                .flatten()
                .flat_map(|e| std::fs::read_dir(e.path()).into_iter().flatten().flatten())
                .filter(|e| e.file_name().to_string_lossy().starts_with("h-"))
                .collect();
            if leftover.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "leftover holder sockets after kill-server: {leftover:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A live `tmxr __holder` running a shell survives a server restart when the
/// new server adopts `server.state` from its private state directory: the
/// running program keeps its PID and pane ID (`%7`), retains its output,
/// accepts new input, and commands run inside the adopted pane still resolve
/// their own pane ID via `instance_id` in `$TMXR`.
#[test]
fn pane_holders_survive_server_restart_via_adoption() {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;
    use tmxr_proto::holder::{
        FromHolder, HOLDER_PROTOCOL_VERSION, HolderCaps, SpawnRequest, ToHolder, read_holder_msg,
        write_holder_msg,
    };
    use tmxr_proto::socket::{ENV_TMXR, ENV_TMXR_PANE, Endpoint, format_tmxr_env_with_instance};
    use tmxr_server::state_file::{
        STATE_FILE_NAME, SavedPane, SavedSession, SavedWindow, ServerState, encode_state_bytes,
        server_state_key,
    };

    let t = Tmxr::new("adopt");
    let cfg = format!(
        "pane-holders = true\npane-holder-timeout = 0\n{}",
        std::fs::read_to_string(&t.config).unwrap()
    );
    std::fs::write(&t.config, cfg).unwrap();

    let sock_dir = t.dir.path().join("sock");
    std::fs::create_dir_all(&sock_dir).unwrap();
    #[cfg(unix)]
    let server_sock = sock_dir.join("adopt.sock").display().to_string();
    #[cfg(windows)]
    let server_sock = format!(r"\\.\pipe\tmxr-adopt-srv-{}", std::process::id());
    let server_ep = Endpoint::resolve(Some(Path::new(&server_sock)), None).unwrap();

    #[cfg(unix)]
    let holder_sock = sock_dir.join("h-adopt-7.sock").display().to_string();
    #[cfg(windows)]
    let holder_sock = format!(r"\\.\pipe\tmxr-adopt-h-{}-7", std::process::id());
    let holder_ep = Endpoint::resolve(Some(Path::new(&holder_sock)), None).unwrap();

    let mut holder_child = tmxr_term::child::command(env!("CARGO_BIN_EXE_tmxr"))
        .args(["__holder", &holder_sock])
        .envs(t.env())
        .spawn()
        .expect("spawn tmxr __holder");

    // Connect to the holder and spawn an interactive shell inside pane %7.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match holder_ep.connect() {
            Ok(s) => break s,
            Err(e) if Instant::now() >= deadline => {
                let _ = holder_child.kill();
                panic!("could not connect to holder: {e}");
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };

    let token = [0xAB; 16];
    let instance_id = 0xfeed_face_cafe_babe;
    write_holder_msg(
        &mut stream,
        &ToHolder::Hello {
            version: HOLDER_PROTOCOL_VERSION,
            caps: HolderCaps::NONE,
            token,
            orphan_timeout_ms: None,
        },
    )
    .unwrap();
    match read_holder_msg::<_, FromHolder>(&mut stream).unwrap() {
        Some(FromHolder::Hello { .. }) => {}
        other => panic!("unexpected initial Hello: {other:?}"),
    }

    let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
    // Use bogus old server PID 1 in TMXR so the restarted server can ONLY
    // recognise this pane via `instance_id`.
    let tmxr_val = format_tmxr_env_with_instance(&server_ep, 1, instance_id, Some(2));
    let spawn_req = SpawnRequest {
        argv: vec![shell.to_owned()],
        cwd: Some(t.dir.path().to_path_buf()),
        env: vec![
            ("TERM".into(), "xterm-256color".into()),
            (ENV_TMXR.into(), tmxr_val),
            (ENV_TMXR_PANE.into(), "%7".into()),
        ],
        unset_env: Vec::new(),
        cols: 80,
        rows: 24,
        pixel_width: 0,
        pixel_height: 0,
        login_shell: false,
        spawn_id: 5,
        pane_id: 7,
    };
    write_holder_msg(&mut stream, &ToHolder::Spawn(spawn_req)).unwrap();
    let child_pid = match read_holder_msg::<_, FromHolder>(&mut stream).unwrap() {
        Some(FromHolder::Hello { pid: Some(pid), .. }) => pid,
        other => panic!("unexpected Spawn reply: {other:?}"),
    };
    write_holder_msg(&mut stream, &ToHolder::TakeFrom { seq: 0 }).unwrap();
    match read_holder_msg::<_, FromHolder>(&mut stream).unwrap() {
        Some(FromHolder::TakeFromReply { .. }) => {}
        other => panic!("unexpected TakeFromReply: {other:?}"),
    }

    // Send a command before the server restart and wait until the holder's
    // ring has recorded its output.
    write_holder_msg(
        &mut stream,
        &ToHolder::Input(b"echo before-restart\r\n".to_vec()),
    )
    .unwrap();
    let mut seen = Vec::new();
    let mut last_seq = 0u64;
    let out_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < out_deadline {
        match read_holder_msg::<_, FromHolder>(&mut stream).unwrap() {
            Some(FromHolder::Output { seq, bytes }) => {
                last_seq = seq + bytes.len() as u64;
                seen.extend_from_slice(&bytes);
                let text = String::from_utf8_lossy(&seen);
                if text.contains("before-restart") {
                    break;
                }
            }
            Some(other) => panic!("unexpected holder msg while waiting for output: {other:?}"),
            None => panic!("holder closed stream prematurely"),
        }
    }
    assert!(
        String::from_utf8_lossy(&seen).contains("before-restart"),
        "shell never printed before-restart"
    );

    // Put the holder into Going mode and disconnect (simulating old server exit).
    write_holder_msg(
        &mut stream,
        &ToHolder::Going {
            snapshot_seq: last_seq,
        },
    )
    .unwrap();
    drop(stream);

    // Write `server.state` into the new server's private state directory.
    let state_dir = t
        .dir
        .path()
        .join("state")
        .join("tmxr")
        .join("servers")
        .join(server_state_key(&server_ep));
    std::fs::create_dir_all(&state_dir).unwrap();

    let layout =
        r#"{"V":2,"L":{"t":"p","w":80,"h":24,"x":0,"y":0,"a":true,"i":0,"I":"%7"}}"#.to_owned();
    let state = ServerState {
        instance_id,
        holder_token: token,
        next_pane: 8,
        next_window: 4,
        next_session: 3,
        next_spawn: 6,
        next_buffer: 0,
        next_pipe: 0,
        global_env: Vec::new(),
        global_hooks: BTreeMap::new(),
        global_user_options: BTreeMap::new(),
        global_window_user_options: BTreeMap::new(),
        sessions: vec![SavedSession {
            id: 2,
            name: "adopted".into(),
            windows: BTreeMap::from([(0, 3)]),
            current: 0,
            stack: Vec::new(),
            cwd: t.dir.path().to_path_buf(),
            env: Vec::new(),
            user_options: BTreeMap::new(),
            options: BTreeMap::new(),
            hooks: BTreeMap::new(),
            created_unix_secs: 1_700_000_000,
            activity_unix_secs: 1_700_000_000,
            last_attached_unix_secs: None,
        }],
        groups: Vec::new(),
        windows: vec![SavedWindow {
            id: 3,
            name: "main".into(),
            layout,
            order: vec![7],
            active: 7,
            last_panes: Vec::new(),
            zoomed: false,
            cols: 80,
            rows: 24,
            xpixel: 0,
            ypixel: 0,
            preset: 0,
            old_layout: None,
            bell: BTreeSet::new(),
            activity: BTreeSet::new(),
            silence: BTreeSet::new(),
            user_options: BTreeMap::new(),
            options: BTreeMap::new(),
            hooks: BTreeMap::new(),
        }],
        panes: vec![SavedPane {
            id: 7,
            window: 3,
            spawn_id: 5,
            argv: vec![shell.to_owned()],
            start_cwd: t.dir.path().to_path_buf(),
            title: Some("adopted-pane".into()),
            cols: 80,
            rows: 24,
            dead: None,
            dead_time_unix_secs: None,
            dead_signal: None,
            input_off: false,
            empty: false,
            holder_endpoint: Some(holder_sock.clone()),
            snapshot_seq: None,
            user_options: BTreeMap::new(),
            options: BTreeMap::new(),
            hooks: BTreeMap::new(),
        }],
        marked: None,
        buffers: Vec::new(),
    };
    let state_bytes = encode_state_bytes(&state).unwrap();
    std::fs::write(state_dir.join(STATE_FILE_NAME), state_bytes).unwrap();

    // Start the new server: it adopts `server.state` and reconnects to our holder.
    let start = t.output_at(&server_sock, &["start-server"]);
    assert!(
        start.status.success(),
        "start-server failed: {}",
        String::from_utf8_lossy(&start.stderr)
    );

    let run_at = |args: &[&str]| {
        let out = t.output_at(&server_sock, args);
        assert!(
            out.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    // Exact session, window, pane IDs and surviving child PID were preserved.
    let info = run_at(&[
        "list-panes",
        "-a",
        "-F",
        "#{session_id}:#{session_name}:#{window_id}:#{pane_id}:#{pane_pid}",
    ]);
    assert_eq!(info.trim(), format!("$2:adopted:@3:%7:{child_pid}"));

    // Output from before the restart was replayed into the pane's screen.
    let wait_capture = |needle: &str| {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            let text = run_at(&["capture-pane", "-p", "-t", "%7"]);
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < dl,
                "timed out waiting for {needle:?} in adopted pane:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    wait_capture("before-restart");

    // The adopted pane still accepts live input and produces output.
    run_at(&["send-keys", "-t", "%7", "echo after-restart", "Enter"]);
    wait_capture("after-restart");

    // Running a `tmxr` command INSIDE the adopted pane still recognises its
    // own pane ID (`%7`) via `instance_id` in `$TMXR` despite the new server PID.
    let cmd = format!(
        "\"{}\" display-message -p \"MYPANE=#{{pane_id}}\"",
        env!("CARGO_BIN_EXE_tmxr")
    );
    run_at(&["send-keys", "-t", "%7", &cmd, "Enter"]);
    wait_capture("MYPANE=%7");

    // Clean shutdown closes the adopted holder.
    run_at(&["kill-server"]);
    let exit_dl = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(_)) = holder_child.try_wait() {
            break;
        }
        assert!(
            Instant::now() < exit_dl,
            "adopted holder did not exit after kill-server"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Frozen `TMXC` control frame upgrade handoff:
/// - `ControlOp::Upgrade` with `client_protocol <= PROTOCOL_VERSION` is refused
///   (upwards-only).
/// - `ControlOp::Upgrade` with `client_protocol > PROTOCOL_VERSION` saves
///   server state + emulator snapshots, puts holders into `Going` mode without
///   closing them, replies `ControlReply::Ok`, and exits the old server.
/// - Starting a new server on the same endpoint adopts the live holder with
///   the exact same pane ID and shell PID, retains screen output, and accepts
///   new input.
/// - `ControlOp::KillServer` closes holders and exits the server cleanly.
#[test]
fn pane_holders_upgrade_handoff_preserves_running_pane() {
    use std::path::Path;
    use tmxr_proto::PROTOCOL_VERSION;
    use tmxr_proto::control::{ControlOp, ControlReply, read_control_reply, write_control_op};
    use tmxr_proto::socket::Endpoint;

    let t = Tmxr::new("upgrade");
    let cfg = format!(
        "pane-holders = true\npane-holder-timeout = 0\n{}",
        std::fs::read_to_string(&t.config).unwrap()
    );
    std::fs::write(&t.config, cfg).unwrap();

    let sock_dir = t.dir.path().join("sock");
    std::fs::create_dir_all(&sock_dir).unwrap();
    #[cfg(unix)]
    let server_sock = sock_dir.join("upgrade.sock").display().to_string();
    #[cfg(windows)]
    let server_sock = format!(r"\\.\pipe\tmxr-upgrade-srv-{}", std::process::id());
    let server_ep = Endpoint::resolve(Some(Path::new(&server_sock)), None).unwrap();

    let run_at = |args: &[&str]| {
        let out = t.output_at(&server_sock, args);
        assert!(
            out.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    run_at(&["new-session", "-d", "-s", "upg"]);
    // Wait for the shell prompt / command output in the initial pane.
    let wait_capture = |needle: &str| {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            let text = run_at(&["capture-pane", "-p", "-t", "upg:0.0"]);
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < dl,
                "timed out waiting for {needle:?} in pane:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    run_at(&["send-keys", "-t", "upg:0.0", "echo before-upgrade", "Enter"]);
    wait_capture("before-upgrade");

    let before_info = run_at(&[
        "display-message",
        "-p",
        "-t",
        "upg:0.0",
        "#{pid}:#{pane_id}:#{pane_pid}",
    ]);
    let parts: Vec<&str> = before_info.trim().split(':').collect();
    assert_eq!(parts.len(), 3, "unexpected info: {before_info:?}");
    let old_server_pid = parts[0].to_owned();
    let pane_id = parts[1].to_owned();
    let pane_pid = parts[2].to_owned();

    let send_ctrl = |op: &ControlOp| -> ControlReply {
        let mut s = server_ep.connect().expect("connect for control frame");
        write_control_op(&mut s, op).expect("write control op");
        read_control_reply(&mut s).expect("read control reply")
    };

    // Upwards-only: equal or lower protocol versions are refused.
    match send_ctrl(&ControlOp::Upgrade {
        client_protocol: PROTOCOL_VERSION,
    }) {
        ControlReply::Refused(msg) => {
            assert!(
                msg.contains("up to date"),
                "unexpected refusal message: {msg:?}"
            );
        }
        other => panic!("expected Refused for equal protocol, got {other:?}"),
    }
    match send_ctrl(&ControlOp::Upgrade {
        client_protocol: PROTOCOL_VERSION - 1,
    }) {
        ControlReply::Refused(_) => {}
        other => panic!("expected Refused for older protocol, got {other:?}"),
    }

    // Newer protocol triggers the upgrade handoff.
    let reply = send_ctrl(&ControlOp::Upgrade {
        client_protocol: PROTOCOL_VERSION + 1,
    });
    assert_eq!(reply, ControlReply::Ok);

    // Wait for the old server to release its endpoint and exit.
    let exit_dl = Instant::now() + Duration::from_secs(10);
    loop {
        if server_ep.connect().is_err() {
            break;
        }
        assert!(
            Instant::now() < exit_dl,
            "old server did not exit after ControlOp::Upgrade"
        );
        std::thread::sleep(Duration::from_millis(25));
    }

    // Start the replacement server: it adopts state and reconnects to the live holder.
    run_at(&["start-server"]);

    let after_info = run_at(&[
        "display-message",
        "-p",
        "-t",
        "upg:0.0",
        "#{pid}:#{pane_id}:#{pane_pid}",
    ]);
    let after_parts: Vec<&str> = after_info.trim().split(':').collect();
    assert_eq!(
        after_parts.len(),
        3,
        "unexpected after info: {after_info:?}"
    );
    assert_ne!(
        after_parts[0], old_server_pid,
        "expected a new server process"
    );
    assert_eq!(after_parts[1], pane_id, "pane_id must be preserved");
    assert_eq!(
        after_parts[2], pane_pid,
        "running shell PID must survive upgrade handoff"
    );

    wait_capture("before-upgrade");
    run_at(&["send-keys", "-t", "upg:0.0", "echo after-upgrade", "Enter"]);
    wait_capture("after-upgrade");

    // ControlOp::KillServer cleanly shuts down the server and closes holders.
    assert_eq!(send_ctrl(&ControlOp::KillServer), ControlReply::Ok);
    let kill_dl = Instant::now() + Duration::from_secs(10);
    loop {
        if server_ep.connect().is_err() {
            break;
        }
        assert!(
            Instant::now() < kill_dl,
            "server did not exit after ControlOp::KillServer"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// `pipe-pane` on a holder-backed pane runs inside the holder process so it
/// survives an upgrade handoff without losing or duplicating output, keeps
/// `#{pane_pipe}` accurate across adoption, and stops cleanly on empty
/// `pipe-pane`.
#[test]
fn pane_holders_pipe_pane_survives_upgrade_handoff() {
    use std::path::Path;
    use tmxr_proto::PROTOCOL_VERSION;
    use tmxr_proto::control::{ControlOp, ControlReply, read_control_reply, write_control_op};
    use tmxr_proto::socket::Endpoint;

    let t = Tmxr::new("upgradepipe");
    let log = t.dir.path().join("holder-pipe.log");
    #[cfg(unix)]
    let pipe_cmd = format!("cat >> '{}'", log.display());
    #[cfg(windows)]
    let pipe_cmd = {
        let escaped = log.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$in = [Console]::OpenStandardInput(); \
             $out = [IO.FileStream]::new('{escaped}', [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite); \
             $buf = New-Object byte[] 4096; \
             try {{ while (($r = $in.Read($buf, 0, $buf.Length)) -gt 0) {{ $out.Write($buf, 0, $r); $out.Flush() }} }} \
             finally {{ $out.Dispose() }}"
        );
        let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let encoded = tmxr_server::util::base64(&utf16);
        format!("powershell.exe -NoProfile -NonInteractive -EncodedCommand {encoded}")
    };

    let cfg = format!(
        "pane-holders = true\npane-holder-timeout = 0\n{}",
        std::fs::read_to_string(&t.config).unwrap()
    );
    std::fs::write(&t.config, cfg).unwrap();

    let sock_dir = t.dir.path().join("sock");
    std::fs::create_dir_all(&sock_dir).unwrap();
    #[cfg(unix)]
    let server_sock = sock_dir.join("upgrade-pipe.sock").display().to_string();
    #[cfg(windows)]
    let server_sock = format!(r"\\.\pipe\tmxr-upgrade-pipe-srv-{}", std::process::id());
    let server_ep = Endpoint::resolve(Some(Path::new(&server_sock)), None).unwrap();

    let run_at = |args: &[&str]| {
        let out = t.output_at(&server_sock, args);
        assert!(
            out.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let wait_capture = |needle: &str| {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            let text = run_at(&["capture-pane", "-p", "-t", "upgp:0.0"]);
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < dl,
                "timed out waiting for {needle:?} in pane:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    let wait_log = |needle: &str| {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(content) = std::fs::read_to_string(&log)
                && content.contains(needle)
            {
                return content;
            }
            assert!(
                Instant::now() < dl,
                "timed out waiting for {needle:?} in pipe log: {:?}",
                std::fs::read_to_string(&log)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    let piped = || {
        run_at(&["display-message", "-p", "-t", "upgp:0.0", "#{pane_pipe}"])
            .trim()
            .to_owned()
    };

    let wait_prompt = || {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            let text = run_at(&["capture-pane", "-p", "-t", "upgp:0.0"]);
            if text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .is_some_and(|l| l.trim_end().ends_with(['>', '$', '#']))
            {
                return;
            }
            assert!(
                Instant::now() < dl,
                "timed out waiting for shell prompt in pane:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    #[cfg(unix)]
    let print_marker = |a: &str, b: &str| format!("printf '%s-%s\\n' {a} {b}");
    #[cfg(windows)]
    let print_marker = |a: &str, b: &str| format!("echo {a}^-{b}");

    run_at(&["new-session", "-d", "-s", "upgp"]);
    wait_prompt();
    assert_eq!(piped(), "0");

    run_at(&["pipe-pane", "-t", "upgp:0.0", &pipe_cmd]);
    assert_eq!(piped(), "1");

    let before_cmd = print_marker("HPIPE", "BEFORE1");
    run_at(&["send-keys", "-t", "upgp:0.0", &before_cmd, "Enter"]);
    wait_capture("HPIPE-BEFORE1");
    wait_log("HPIPE-BEFORE1");

    let send_ctrl = |op: &ControlOp| -> ControlReply {
        let mut s = server_ep.connect().expect("connect for control frame");
        write_control_op(&mut s, op).expect("write control op");
        read_control_reply(&mut s).expect("read control reply")
    };

    // Upgrade handoff: old server exits, replacement server adopts the live holder.
    assert_eq!(
        send_ctrl(&ControlOp::Upgrade {
            client_protocol: PROTOCOL_VERSION + 1,
        }),
        ControlReply::Ok
    );
    let exit_dl = Instant::now() + Duration::from_secs(10);
    loop {
        if server_ep.connect().is_err() {
            break;
        }
        assert!(
            Instant::now() < exit_dl,
            "old server did not exit after ControlOp::Upgrade"
        );
        std::thread::sleep(Duration::from_millis(25));
    }

    run_at(&["start-server"]);
    assert_eq!(
        piped(),
        "1",
        "#{{pane_pipe}} must remain 1 after upgrade handoff"
    );

    let after_cmd = print_marker("HPIPE", "AFTER2");
    run_at(&["send-keys", "-t", "upgp:0.0", &after_cmd, "Enter"]);
    wait_capture("HPIPE-AFTER2");

    // Empty pipe-pane stops the pipe cleanly and updates #{pane_pipe}.
    run_at(&["pipe-pane", "-t", "upgp:0.0"]);
    assert_eq!(piped(), "0");

    let content = wait_log("HPIPE-AFTER2");
    #[cfg(unix)]
    {
        assert_eq!(
            content.matches("HPIPE-BEFORE1").count(),
            1,
            "pre-upgrade marker must appear exactly once in pipe log:\n{content}"
        );
        assert_eq!(
            content.matches("HPIPE-AFTER2").count(),
            1,
            "post-upgrade marker must appear exactly once in pipe log:\n{content}"
        );
    }
    #[cfg(windows)]
    {
        // Bundled ConPTY can repaint visible rows of its virtual screen on
        // reconnect/resize, so a marker still on screen may appear more than
        // once in the raw byte stream.
        assert!(
            content.contains("HPIPE-BEFORE1"),
            "pre-upgrade marker must appear in pipe log:\n{content}"
        );
        assert!(
            content.contains("HPIPE-AFTER2"),
            "post-upgrade marker must appear in pipe log:\n{content}"
        );
    }

    // -o toggles open and closed on holder-backed panes too.
    run_at(&["pipe-pane", "-o", "-t", "upgp:0.0", &pipe_cmd]);
    assert_eq!(piped(), "1");
    run_at(&["pipe-pane", "-o", "-t", "upgp:0.0", &pipe_cmd]);
    assert_eq!(piped(), "0");

    assert_eq!(send_ctrl(&ControlOp::KillServer), ControlReply::Ok);
    let kill_dl = Instant::now() + Duration::from_secs(10);
    loop {
        if server_ep.connect().is_err() {
            break;
        }
        assert!(
            Instant::now() < kill_dl,
            "server did not exit after ControlOp::KillServer"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Terminate `pid` abruptly (`SIGKILL` on Unix, `taskkill /F` on Windows).
fn kill_pid_hard(pid: u32) {
    #[cfg(unix)]
    {
        // SAFETY: `kill` takes no pointers.
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        assert_eq!(
            rc,
            0,
            "SIGKILL on pid {pid} failed: {}",
            std::io::Error::last_os_error()
        );
    }
    #[cfg(windows)]
    {
        let status = tmxr_term::child::command("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("run taskkill");
        assert!(status.success(), "taskkill /F /PID {pid} failed");
    }
}

/// Collect all `h-*` holder socket paths under `sock_root` (Unix).
#[cfg(unix)]
fn holder_sockets(sock_root: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(sock_root)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|e| {
            let p = e.path();
            if p.is_dir() {
                std::fs::read_dir(p)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|c| c.path())
                    .collect::<Vec<_>>()
            } else {
                vec![p]
            }
        })
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("h-"))
        })
        .collect()
}

/// Wait for a shell prompt in `target` on the server at `server_sock` before
/// typing, so Windows ConPTY does not stall on an early Enter.
fn wait_prompt_at(t: &Tmxr, server_sock: &str, target: &str) {
    let dl = Instant::now() + Duration::from_secs(10);
    loop {
        let out = t.output_at(server_sock, &["capture-pane", "-p", "-t", target]);
        assert!(
            out.status.success(),
            "capture-pane failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        if text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.trim_end().ends_with(['>', '$', '#']))
        {
            return;
        }
        assert!(
            Instant::now() < dl,
            "timed out waiting for shell prompt in {target}:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Shell command that prints `{a}-{b}` without containing `{a}-{b}` literally
/// in the command line, so echoing the command cannot match the output.
fn print_marker_cmd(a: &str, b: &str) -> String {
    #[cfg(unix)]
    {
        format!("printf '%s-%s\\n' {a} {b}")
    }
    #[cfg(windows)]
    {
        format!("echo {a}^-{b}")
    }
}

/// With `pane-holders = true`, `respawn-pane -k` starts a new child process
/// inside the exact same `tmxr __holder` process (same holder socket path and
/// inode on Unix, same pane ID, new child PID).
#[test]
fn pane_holders_respawn_pane_reuses_same_holder_process() {
    let t = Tmxr::new("hrespawn");
    let cfg = format!(
        "pane-holders = true\npane-holder-timeout = 0\n{}",
        std::fs::read_to_string(&t.config).unwrap()
    );
    std::fs::write(&t.config, cfg).unwrap();

    t.run(&["new-session", "-d", "-s", "rs"]);
    t.wait_prompt("rs:0.0");
    t.run(&["send-keys", "-t", "rs:0.0", "echo before-hrespawn", "Enter"]);
    t.wait_run(
        &["capture-pane", "-p", "-t", "rs:0.0"],
        "before-hrespawn",
        |o| o.lines().any(|l| l.trim() == "before-hrespawn"),
    );

    let pane_id_before = t
        .run(&["display-message", "-p", "-t", "rs:0.0", "#{pane_id}"])
        .trim()
        .to_owned();
    let pid_before: u32 = t
        .run(&["display-message", "-p", "-t", "rs:0.0", "#{pane_pid}"])
        .trim()
        .parse()
        .unwrap();

    #[cfg(unix)]
    let (sock_before, ino_before) = {
        use std::os::unix::fs::MetadataExt as _;
        let socks = holder_sockets(&t.dir.path().join("sock"));
        assert_eq!(socks.len(), 1, "expected 1 holder socket, got {socks:?}");
        let ino = std::fs::metadata(&socks[0]).unwrap().ino();
        (socks[0].clone(), ino)
    };

    #[cfg(unix)]
    let cmd = ["/bin/sh", "-c", "echo after-hrespawn; exec sleep 30"];
    #[cfg(windows)]
    let cmd = [
        "cmd.exe",
        "/d",
        "/c",
        "echo after-hrespawn& ping -n 30 127.0.0.1 >NUL",
    ];
    let mut respawn = vec!["respawn-pane", "-k", "-t", "rs:0.0"];
    respawn.extend(cmd);
    t.run(&respawn);
    t.wait_run(
        &["capture-pane", "-p", "-t", "rs:0.0"],
        "after-hrespawn",
        |o| o.lines().any(|l| l.trim() == "after-hrespawn"),
    );

    let pane_id_after = t
        .run(&["display-message", "-p", "-t", "rs:0.0", "#{pane_id}"])
        .trim()
        .to_owned();
    let pid_after: u32 = t
        .run(&["display-message", "-p", "-t", "rs:0.0", "#{pane_pid}"])
        .trim()
        .parse()
        .unwrap();
    assert_eq!(pane_id_after, pane_id_before);
    assert_ne!(
        pid_after, pid_before,
        "respawn-pane must start a new child process"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let socks = holder_sockets(&t.dir.path().join("sock"));
        assert_eq!(
            socks,
            vec![sock_before.clone()],
            "respawn-pane must reuse the same holder socket"
        );
        let ino_after = std::fs::metadata(&sock_before).unwrap().ino();
        assert_eq!(
            ino_after, ino_before,
            "holder socket inode changed across respawn-pane"
        );
    }

    t.run(&["kill-server"]);
}

/// With `pane-holder-timeout = 2`, an orphaned holder exits shortly after the
/// server dies abruptly; with `pane-holder-timeout = 0`, it stays alive past
/// that window and is adopted by a restarted server with gap output preserved.
#[test]
fn pane_holders_orphan_timeout_on_vs_off() {
    use std::path::Path;
    use tmxr_proto::socket::Endpoint;

    // Part 1: `pane-holder-timeout = 2` -> orphaned holder exits after ~2s.
    {
        let t = Tmxr::new("htimeout-on");
        let cfg = format!(
            "pane-holders = true\npane-holder-timeout = 2\n{}",
            std::fs::read_to_string(&t.config).unwrap()
        );
        std::fs::write(&t.config, cfg).unwrap();

        let sock_dir = t.dir.path().join("sock");
        std::fs::create_dir_all(&sock_dir).unwrap();
        #[cfg(unix)]
        let server_sock = sock_dir.join("timeout-on.sock").display().to_string();
        #[cfg(windows)]
        let server_sock = format!(r"\\.\pipe\tmxr-to-on-srv-{}", std::process::id());
        #[cfg(windows)]
        let server_ep = Endpoint::resolve(Some(Path::new(&server_sock)), None).unwrap();

        let run_at = |args: &[&str]| {
            let out = t.output_at(&server_sock, args);
            assert!(
                out.status.success(),
                "{args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };

        run_at(&["new-session", "-d", "-s", "to"]);
        wait_prompt_at(&t, &server_sock, "to:0.0");
        let info = run_at(&["display-message", "-p", "-t", "to:0.0", "#{pid}:#{pane_id}"]);
        let mut parts = info.trim().split(':');
        let server_pid: u32 = parts.next().unwrap().parse().unwrap();
        #[cfg(windows)]
        let pane_id: u32 = parts
            .next()
            .unwrap()
            .trim_start_matches('%')
            .parse()
            .unwrap();

        #[cfg(unix)]
        let holder_sock = {
            let socks = holder_sockets(&sock_dir);
            assert_eq!(socks.len(), 1, "expected 1 holder socket, got {socks:?}");
            socks[0].clone()
        };

        kill_pid_hard(server_pid);

        #[cfg(unix)]
        {
            // Should still be alive briefly before the 2s orphan timeout fires.
            std::thread::sleep(Duration::from_millis(200));
            assert!(
                holder_sock.exists(),
                "holder exited before 2s orphan timeout"
            );
            // And should exit and remove its socket within a few seconds.
            let dl = Instant::now() + Duration::from_secs(10);
            while holder_sock.exists() {
                assert!(
                    Instant::now() < dl,
                    "orphaned holder did not exit after pane-holder-timeout = 2"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        #[cfg(windows)]
        {
            let holder_ep = Endpoint::holder(&server_ep, pane_id).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            let dl = Instant::now() + Duration::from_secs(10);
            while holder_ep.connect().is_ok() {
                assert!(
                    Instant::now() < dl,
                    "orphaned holder did not exit after pane-holder-timeout = 2"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    // Part 2: `pane-holder-timeout = 0` -> orphaned holder stays alive and is
    // adopted with output written during the gap preserved.
    {
        let t = Tmxr::new("htimeout-off");
        let cfg = format!(
            "pane-holders = true\npane-holder-timeout = 0\n{}",
            std::fs::read_to_string(&t.config).unwrap()
        );
        std::fs::write(&t.config, cfg).unwrap();

        let sock_dir = t.dir.path().join("sock");
        std::fs::create_dir_all(&sock_dir).unwrap();
        #[cfg(unix)]
        let server_sock = sock_dir.join("timeout-off.sock").display().to_string();
        #[cfg(windows)]
        let server_sock = format!(r"\\.\pipe\tmxr-to-off-srv-{}", std::process::id());
        let server_ep = Endpoint::resolve(Some(Path::new(&server_sock)), None).unwrap();

        let run_at = |args: &[&str]| {
            let out = t.output_at(&server_sock, args);
            assert!(
                out.status.success(),
                "{args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };

        run_at(&["new-session", "-d", "-s", "keep"]);
        wait_prompt_at(&t, &server_sock, "keep:0.0");
        let ready_cmd = print_marker_cmd("KEEP", "READY");
        run_at(&["send-keys", "-t", "keep:0.0", &ready_cmd, "Enter"]);
        let dl = Instant::now() + Duration::from_secs(10);
        while !run_at(&["capture-pane", "-p", "-t", "keep:0.0"]).contains("KEEP-READY") {
            assert!(Instant::now() < dl, "timed out waiting for KEEP-READY");
            std::thread::sleep(Duration::from_millis(50));
        }

        let info = run_at(&[
            "display-message",
            "-p",
            "-t",
            "keep:0.0",
            "#{pid}:#{pane_pid}",
        ]);
        let mut parts = info.trim().split(':');
        let old_server_pid: u32 = parts.next().unwrap().parse().unwrap();
        let pane_pid = parts.next().unwrap().to_owned();

        let kept_print = print_marker_cmd("ORPHAN", "KEPT");
        #[cfg(unix)]
        let gap_cmd = format!("sleep 1; {kept_print}");
        #[cfg(windows)]
        let gap_cmd = format!("ping -n 2 127.0.0.1 >NUL & {kept_print}");
        run_at(&["send-keys", "-t", "keep:0.0", &gap_cmd, "Enter"]);

        kill_pid_hard(old_server_pid);
        let dead_dl = Instant::now() + Duration::from_secs(5);
        while server_ep.connect().is_ok() {
            assert!(Instant::now() < dead_dl, "killed server still connectable");
            std::thread::sleep(Duration::from_millis(25));
        }

        // Stay without a server well past the 2s timeout used in Part 1.
        std::thread::sleep(Duration::from_secs(3));

        run_at(&["start-server"]);
        let after_pane_pid = run_at(&["display-message", "-p", "-t", "keep:0.0", "#{pane_pid}"])
            .trim()
            .to_owned();
        assert_eq!(after_pane_pid, pane_pid);

        let cap_dl = Instant::now() + Duration::from_secs(10);
        loop {
            let cap = run_at(&["capture-pane", "-p", "-t", "keep:0.0"]);
            if cap.contains("ORPHAN-KEPT") {
                break;
            }
            assert!(
                Instant::now() < cap_dl,
                "gap output missing after adoption:\n{cap}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        run_at(&["kill-server"]);
    }
}

/// Abruptly killing the server process (`SIGKILL` / `taskkill /F`) while a
/// holder-backed pane is running and printing output in the gap leaves the
/// holder alive; starting a new server adopts the pane and replays the output
/// written while the server was dead.
#[test]
fn pane_holders_abrupt_server_death_adopts_gap_output() {
    use std::path::Path;
    use tmxr_proto::socket::Endpoint;

    let t = Tmxr::new("hcrash");
    let cfg = format!(
        "pane-holders = true\npane-holder-timeout = 0\n{}",
        std::fs::read_to_string(&t.config).unwrap()
    );
    std::fs::write(&t.config, cfg).unwrap();

    let sock_dir = t.dir.path().join("sock");
    std::fs::create_dir_all(&sock_dir).unwrap();
    #[cfg(unix)]
    let server_sock = sock_dir.join("crash.sock").display().to_string();
    #[cfg(windows)]
    let server_sock = format!(r"\\.\pipe\tmxr-crash-srv-{}", std::process::id());
    let server_ep = Endpoint::resolve(Some(Path::new(&server_sock)), None).unwrap();

    let run_at = |args: &[&str]| {
        let out = t.output_at(&server_sock, args);
        assert!(
            out.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let wait_capture = |needle: &str| {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            let text = run_at(&["capture-pane", "-p", "-t", "crash:0.0"]);
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < dl,
                "timed out waiting for {needle:?} in pane:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    run_at(&["new-session", "-d", "-s", "crash"]);
    wait_prompt_at(&t, &server_sock, "crash:0.0");
    let before_cmd = print_marker_cmd("CRASH", "BEFORE");
    run_at(&["send-keys", "-t", "crash:0.0", &before_cmd, "Enter"]);
    wait_capture("CRASH-BEFORE");

    let before_info = run_at(&[
        "display-message",
        "-p",
        "-t",
        "crash:0.0",
        "#{pid}:#{pane_id}:#{pane_pid}",
    ]);
    let parts: Vec<&str> = before_info.trim().split(':').collect();
    assert_eq!(parts.len(), 3, "unexpected info: {before_info:?}");
    let old_server_pid: u32 = parts[0].parse().unwrap();
    let pane_id = parts[1].to_owned();
    let pane_pid = parts[2].to_owned();

    // Schedule output to be printed while the server is dead.
    let gap_print = print_marker_cmd("CRASH", "INGAP");
    #[cfg(unix)]
    let gap_cmd = format!("sleep 1; {gap_print}");
    #[cfg(windows)]
    let gap_cmd = format!("ping -n 2 127.0.0.1 >NUL & {gap_print}");
    run_at(&["send-keys", "-t", "crash:0.0", &gap_cmd, "Enter"]);

    kill_pid_hard(old_server_pid);
    let dead_dl = Instant::now() + Duration::from_secs(5);
    while server_ep.connect().is_ok() {
        assert!(Instant::now() < dead_dl, "killed server still connectable");
        std::thread::sleep(Duration::from_millis(25));
    }

    // Let the shell print `CRASH-INGAP` while no server is running.
    std::thread::sleep(Duration::from_secs(2));

    // Start a fresh server: it replaces the stale socket and adopts the live holder.
    run_at(&["start-server"]);

    let after_info = run_at(&[
        "display-message",
        "-p",
        "-t",
        "crash:0.0",
        "#{pid}:#{pane_id}:#{pane_pid}",
    ]);
    let after_parts: Vec<&str> = after_info.trim().split(':').collect();
    assert_eq!(after_parts.len(), 3, "unexpected info: {after_info:?}");
    let new_server_pid: u32 = after_parts[0].parse().unwrap();
    assert_ne!(new_server_pid, old_server_pid);
    assert_eq!(after_parts[1], pane_id);
    assert_eq!(after_parts[2], pane_pid);

    wait_capture("CRASH-INGAP");

    // Pane still accepts live input after crash adoption.
    let after_cmd = print_marker_cmd("CRASH", "AFTER");
    run_at(&["send-keys", "-t", "crash:0.0", &after_cmd, "Enter"]);
    wait_capture("CRASH-AFTER");

    run_at(&["kill-server"]);
}
