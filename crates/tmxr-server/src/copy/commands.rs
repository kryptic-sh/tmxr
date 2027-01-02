//! Copy mode as the server drives it: entering and leaving it in a pane, and
//! `send-keys -X` commands sent to a pane in it.

use crate::cmds::Ctx;
use crate::model::PaneId;
use crate::server::Server;

use super::CopyMode;

/// Give `pane`'s copy mode the options it reads: `word-separators`,
/// `wrap-search` and `mode-keys`.
fn take_options(srv: &mut Server, pane: PaneId) {
    let separators = srv.pane_session_options(Some(pane)).word_separators.clone();
    let wrap = srv.pane_options(pane).wrap_search;
    let emacs = srv.pane_options(pane).mode_keys == tmxr_config::ModeKeys::Emacs;
    if let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut()) {
        cm.word_separators = separators;
        cm.wrap_search = wrap;
        cm.emacs = emacs;
    }
}

/// Show `text` in `pane`'s view mode, as tmux's window_copy_add: written to
/// the mode's own screen as terminal output (its colours kept), each line
/// after the first on a new line. A pane not showing a view starts one at
/// its top; one showing it keeps its place as lines are added.
pub fn add_to_view(srv: &mut Server, pane: PaneId, text: &str) {
    let history = srv.pane_session_options(Some(pane)).history_limit;
    let Some(p) = srv.panes.get_mut(&pane) else {
        return;
    };
    let fresh = !p.copy.as_ref().is_some_and(|cm| cm.view);
    if fresh {
        let (rows, cols) = tmxr_term::screen_size(p.emu.screen());
        p.view = Some(tmxr_term::Emulator::new(rows, cols, history));
    }
    let Some(view) = p.view.as_mut() else {
        return;
    };
    let mut written = !fresh;
    for line in text.lines() {
        if written {
            view.process(b"\r\n");
        }
        view.process(line.as_bytes());
        written = true;
    }
    match p.copy.as_mut().filter(|cm| cm.view) {
        Some(cm) => (cm.lines, cm.links) = super::model::snapshot_linked(view.screen()),
        None => {
            if let Some(existing) = p.copy.take() {
                p.saved_copy = Some(existing);
            }
            let mut cm = CopyMode::new(view.screen_mut());
            (cm.view, cm.top, cm.cy, cm.cx) = (true, 0, 0, 0);
            p.copy = Some(cm);
        }
    }
    let window = p.window;
    srv.mark_window_dirty(window);
    if fresh {
        take_options(srv, pane);
        srv.refit_scrollbar(pane);
    }
}

/// Enter copy mode in `pane` (no-op if already in it).
pub fn enter(srv: &mut Server, pane: PaneId, page_up: bool) {
    enter_from(srv, pane, pane, page_up);
}

/// A snapshot of `source`'s screen and history, sized to `pane`'s view.
fn snapshot_for(srv: &mut Server, pane: PaneId, source: PaneId) -> Option<CopyMode> {
    let (rows, cols) = tmxr_term::screen_size(srv.panes.get(&pane)?.emu.screen());
    let emu = &mut srv.panes.get_mut(&source)?.emu;
    let mut cm = CopyMode::new(emu.screen_mut());
    cm.links.from = Some(source);
    cm.prompts = emu.prompt_lines(false);
    cm.outputs = emu.prompt_lines(true);
    cm.times = (0..cm.lines.len()).map(|l| emu.line_time(l)).collect();
    if source != pane {
        cm.source = Some(source);
        cm.resize(cols, rows);
    }
    Some(cm)
}

/// Enter copy mode in `pane` showing `source`'s screen and history
/// (`copy-mode -s`, as tmux's window_copy_init with a source pane); no-op
/// if already in it.
pub fn enter_from(srv: &mut Server, pane: PaneId, source: PaneId, page_up: bool) {
    let entered = srv.panes.get(&pane).is_some_and(|p| p.copy.is_none());
    if entered {
        let mut cm = snapshot_for(srv, pane, source);
        if let Some(p) = srv.panes.get_mut(&pane) {
            if let Some(cm) = cm.as_mut() {
                cm.inherited_search.clone_from(&p.last_search);
            }
            p.copy = cm;
        }
    }
    take_options(srv, pane);
    let Some(p) = srv.panes.get_mut(&pane) else {
        return;
    };
    let mut scrolled = false;
    if page_up && let Some(cm) = p.copy.as_mut() {
        let old_top = cm.top;
        cm.apply("page-up", None);
        scrolled = cm.top != old_top;
    }
    let w = p.window;
    srv.mark_window_dirty(w);
    if entered {
        srv.refit_scrollbar(pane);
    }
    if scrolled {
        srv.show_scrollbar(pane);
    }
}

pub fn leave(srv: &mut Server, pane: PaneId) {
    if let Some(p) = srv.panes.get_mut(&pane) {
        let restored = if p.copy.as_ref().is_some_and(|cm| cm.view) {
            p.view = None;
            p.copy = p.saved_copy.take();
            p.copy.is_some()
        } else {
            p.copy = None;
            p.scrollbar_shown_until = None;
            false
        };
        let w = p.window;
        if restored {
            take_options(srv, pane);
        }
        srv.mark_window_dirty(w);
        srv.refit_scrollbar(pane);
    }
}

/// A copying command's arguments, as tmux's `CP` flags and positionals:
/// `-P` adds no buffer, `-C` sets no clipboard; then copy-pipe's command,
/// and the prefix of the buffer's name.
struct CopyArgs<'a> {
    no_buffer: bool,
    no_clipboard: bool,
    command: Option<&'a str>,
    prefix: Option<&'a str>,
}

/// The copy commands that take flags (`-C`, `-P`), as tmux 3.6's
/// window_copy_cmd_table gives them.
const TAKE_FLAGS: &[&str] = &[
    "copy-end-of-line",
    "copy-end-of-line-and-cancel",
    "copy-pipe-end-of-line",
    "copy-pipe-end-of-line-and-cancel",
    "copy-line",
    "copy-line-and-cancel",
    "copy-pipe-line",
    "copy-pipe-line-and-cancel",
    "copy-pipe-no-clear",
    "copy-pipe",
    "copy-pipe-and-cancel",
    "copy-selection-no-clear",
    "copy-selection",
    "copy-selection-and-cancel",
    "next-prompt",
    "previous-prompt",
];

/// Whether tmux would skip copy command `name` given `args`: it parses them
/// against the command's own flags and drops the command when they do not
/// parse, so one that takes none is skipped when its first argument looks
/// like a flag (`-li`, an incremental search up's text, as `command-prompt
/// -i` writes it after `C-r`), unless `--` comes first.
pub fn refuses_args(name: &str, args: &[String]) -> bool {
    !TAKE_FLAGS.contains(&name)
        && args
            .first()
            .is_some_and(|a| a.len() > 1 && a.starts_with('-') && a != "--")
}

impl<'a> CopyArgs<'a> {
    fn parse(args: &'a [String], pipe: bool) -> Self {
        let mut copy = Self {
            no_buffer: false,
            no_clipboard: false,
            command: None,
            prefix: None,
        };
        let mut rest = args.iter().map(String::as_str);
        let mut positional = Vec::new();
        for arg in rest.by_ref() {
            if arg == "--" {
                break;
            }
            match arg
                .strip_prefix('-')
                .filter(|f| !f.is_empty() && f.chars().all(|c| c == 'P' || c == 'C'))
            {
                Some(flags) => {
                    copy.no_buffer |= flags.contains('P');
                    copy.no_clipboard |= flags.contains('C');
                }
                None => {
                    positional.push(arg);
                    break;
                }
            }
        }
        positional.extend(rest);
        let mut positional = positional.into_iter();
        if pipe {
            copy.command = positional.next();
        }
        copy.prefix = positional.next();
        copy
    }
}

/// `send-keys -X <name>` in a copy-mode pane; a search it makes is kept
/// with the pane, as tmux's window_copy_search keeps `wp->searchstr`.
pub fn command(
    srv: &mut Server,
    ctx: &Ctx,
    pane: PaneId,
    name: &str,
    args: &[String],
) -> Result<(), String> {
    let old_top = srv
        .panes
        .get(&pane)
        .and_then(|p| p.copy.as_ref())
        .map(|cm| cm.top);
    let result = run_command(srv, ctx, pane, name, args);
    let new_top = srv
        .panes
        .get(&pane)
        .and_then(|p| p.copy.as_ref())
        .map(|cm| cm.top);
    if old_top.is_some() && new_top.is_some() && new_top != old_top {
        srv.show_scrollbar(pane);
    }
    if let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut())
        && super::clears_marks(name, cm.emacs)
    {
        cm.clear_marks();
    }
    if let Some(p) = srv.panes.get_mut(&pane)
        && let Some(search) = p.copy.as_ref().and_then(|cm| cm.search.clone())
    {
        p.last_search = Some(search);
    }
    result
}

fn run_command(
    srv: &mut Server,
    ctx: &Ctx,
    pane: PaneId,
    name: &str,
    args: &[String],
) -> Result<(), String> {
    if name == "refresh-from-pane" {
        // A fresh snapshot of the view screen (in view mode) or of the live
        // pane (or the one `copy-mode -s` showed, while it lasts), keeping
        // where the user was.
        let is_view = srv
            .panes
            .get(&pane)
            .and_then(|p| p.copy.as_ref())
            .ok_or("not in a mode")?
            .view;
        let mut fresh = if is_view {
            let p = srv.panes.get_mut(&pane).ok_or("no such pane")?;
            let view = p.view.as_mut().ok_or("no view screen")?;
            let mut cm = CopyMode::new(view.screen_mut());
            cm.view = true;
            cm
        } else {
            let source = srv
                .panes
                .get(&pane)
                .and_then(|p| p.copy.as_ref())
                .and_then(|cm| cm.source)
                .filter(|s| srv.panes.contains_key(s))
                .unwrap_or(pane);
            snapshot_for(srv, pane, source).ok_or("no such pane")?
        };
        let p = srv.panes.get_mut(&pane).ok_or("no such pane")?;
        let old = p.copy.take().ok_or("not in a mode")?;
        fresh.carry_over(&old);
        p.copy = Some(fresh);
        let window = p.window;
        take_options(srv, pane);
        srv.mark_window_dirty(window);
        return Ok(());
    }
    take_options(srv, pane);
    let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut()) else {
        return Err("not in a mode".into());
    };
    match name {
        "cancel" => leave(srv, pane),
        // tmux's: the clipboard gets the selection, the newest buffer gets it
        // added to its end (a new buffer when there is none); then the
        // selection is cleared, or copy mode left.
        "append-selection" | "append-selection-and-cancel" => {
            if let Some(text) = cm.selection_text() {
                srv.copy_to_clipboard(pane, &text);
                match srv.buffers.front_mut() {
                    Some(top) => top.data.push_str(&text),
                    None => srv.add_buffer(text, None),
                }
            }
            if name == "append-selection" {
                if let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut()) {
                    cm.apply("clear-selection", None);
                }
            } else {
                leave(srv, pane);
            }
        }
        "copy-selection"
        | "copy-selection-and-cancel"
        | "copy-selection-no-newlines-and-cancel"
        | "copy-pipe"
        | "copy-pipe-and-cancel"
        | "copy-end-of-line"
        | "copy-end-of-line-and-cancel"
        | "copy-pipe-end-of-line"
        | "copy-pipe-end-of-line-and-cancel"
        | "copy-line"
        | "copy-line-and-cancel"
        | "copy-pipe-line"
        | "copy-pipe-line-and-cancel"
        | "copy-selection-no-clear"
        | "copy-pipe-no-clear" => {
            let whole_lines = matches!(
                name,
                "copy-line"
                    | "copy-line-and-cancel"
                    | "copy-pipe-line"
                    | "copy-pipe-line-and-cancel"
            );
            let text = if whole_lines || name.contains("end-of-line") {
                // From the cursor, or its line's start, to the end of the
                // line the count's lines below, then the selection cleared
                // and the cursor and view put back, as tmux's
                // window_copy_do_copy_line / _end_of_line.
                let (cy, cx, top) = (cm.cy, cm.cx, cm.top);
                let lines = std::mem::take(&mut cm.count).max(1);
                if whole_lines {
                    cm.cx = 0;
                }
                cm.apply("begin-selection", None);
                for _ in 1..lines {
                    cm.apply("cursor-down", None);
                }
                cm.apply("end-of-line", None);
                let text = cm.selection_text();
                cm.apply("clear-selection", None);
                (cm.cy, cm.cx, cm.top) = (cy, cx, top);
                text
            } else {
                cm.selection_text()
            };
            let cancel = name.ends_with("-and-cancel");
            if let Some(mut text) = text {
                if name.contains("no-newlines") {
                    text = text.replace(['\r', '\n'], "");
                }
                let copy = CopyArgs::parse(args, name.starts_with("copy-pipe"));
                let expand = |s: &str| crate::cmds::expand_for(srv, ctx, Some(pane), s);
                // copy-pipe also hands the text to a command: its argument,
                // else the copy-command option.
                let pipe = name.starts_with("copy-pipe").then(|| {
                    copy.command
                        .map_or_else(|| srv.cfg.copy_command.clone(), expand)
                });
                let prefix = copy.prefix.map(expand);
                if let Some(cmd) = pipe.filter(|c| !c.is_empty()) {
                    crate::server::pipe_to_shell(srv, pane, cmd, text.clone());
                }
                if !copy.no_clipboard {
                    srv.copy_to_clipboard(pane, &text);
                }
                if !copy.no_buffer {
                    srv.add_buffer_prefixed(text, prefix.as_deref().unwrap_or("buffer"));
                }
            }
            if cancel {
                leave(srv, pane);
            } else if !name.ends_with("-no-clear")
                && let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut())
            {
                cm.apply("clear-selection", None);
            }
        }
        // The selection to a command (its argument, else copy-command), with
        // no buffer or clipboard; then the selection cleared, kept, or copy
        // mode left, as tmux's window_copy_cmd_pipe*.
        "pipe" | "pipe-no-clear" | "pipe-and-cancel" => {
            if let Some(text) = cm.selection_text() {
                let cmd = args.first().map_or_else(
                    || srv.cfg.copy_command.clone(),
                    |c| crate::cmds::expand_for(srv, ctx, Some(pane), c),
                );
                if !cmd.is_empty() {
                    crate::server::pipe_to_shell(srv, pane, cmd, text);
                }
            }
            if name == "pipe-and-cancel" {
                leave(srv, pane);
            } else if name == "pipe"
                && let Some(cm) = srv.panes.get_mut(&pane).and_then(|p| p.copy.as_mut())
            {
                cm.apply("clear-selection", None);
            }
        }
        // A motion down that leaves copy mode once it is at the bottom, as
        // tmux 3.8's: the scrolls when the view reaches the bottom with no
        // selection made, the cursor when it could not move there.
        "scroll-down-and-cancel"
        | "page-down-and-cancel"
        | "halfpage-down-and-cancel"
        | "cursor-down-and-cancel" => {
            let motion = name.trim_end_matches("-and-cancel");
            let before = cm.cy;
            cm.apply_counted(motion, None);
            let bottom = cm.position().0 == 0;
            let stuck = motion != "cursor-down" || cm.cy == before;
            let selecting = motion != "cursor-down" && cm.anchor.is_some();
            if bottom && stuck && !selecting {
                leave(srv, pane);
            }
        }
        other => {
            if !cm.apply_counted(other, args.first().map(String::as_str)) {
                return Err(format!("unknown copy-mode command: {other}"));
            }
            // Not while a selection is made, as tmux 3.8's (issue 5349).
            let scrolled_out = matches!(other, "scroll-down" | "page-down" | "halfpage-down")
                && cm.scroll_exit
                && cm.anchor.is_none()
                && cm.position().0 == 0;
            if scrolled_out {
                leave(srv, pane);
            }
        }
    }
    if let Some(w) = srv.panes.get(&pane).map(|p| p.window) {
        srv.mark_window_dirty(w);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Environment;

    fn server_with_pane(cols: u16, rows: u16) -> (Server, PaneId) {
        let (mut srv, _rx) = crate::server::testing::with_client(None);
        let sid = srv
            .new_session(
                Some("s".into()),
                std::path::PathBuf::from("/"),
                Environment::default(),
                None,
                None,
                (cols, rows),
            )
            .unwrap();
        let pid = srv.active_pane_of_session(sid).unwrap();
        (srv, pid)
    }

    #[test]
    fn view_mode_stacks_over_copy_mode_and_restores_on_leave() {
        let (mut srv, pid) = server_with_pane(40, 10);
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"line one\r\nline two\r\nline three");
        enter(&mut srv, pid, false);
        command(&mut srv, &Ctx::owner(), pid, "cursor-up", &[]).unwrap();
        let saved_cy = srv.panes[&pid].copy.as_ref().unwrap().cy;
        assert!(!srv.panes[&pid].copy.as_ref().unwrap().view);

        add_to_view(&mut srv, pid, "view output");
        assert!(srv.panes[&pid].copy.as_ref().unwrap().view);
        assert!(srv.panes[&pid].saved_copy.is_some());
        assert_eq!(
            srv.panes[&pid].copy.as_ref().unwrap().cursor_line().trim(),
            "view output"
        );

        // Leaving view mode pops back to the underlying copy mode.
        command(&mut srv, &Ctx::owner(), pid, "cancel", &[]).unwrap();
        let cm = srv.panes[&pid]
            .copy
            .as_ref()
            .expect("copy mode should be restored");
        assert!(!cm.view);
        assert_eq!(cm.cy, saved_cy);
        assert!(srv.panes[&pid].saved_copy.is_none());
        assert!(srv.panes[&pid].view.is_none());

        // Leaving again exits copy mode completely.
        command(&mut srv, &Ctx::owner(), pid, "cancel", &[]).unwrap();
        assert!(srv.panes[&pid].copy.is_none());
    }

    #[test]
    fn view_mode_resizes_view_screen_with_pane() {
        let (mut srv, pid) = server_with_pane(20, 6);
        add_to_view(&mut srv, pid, "first");
        let wid = srv.panes[&pid].window;
        {
            let w = srv.windows.get_mut(&wid).unwrap();
            w.cols = 10;
            w.rows = 6;
        }
        srv.relayout(wid);
        assert_eq!(
            tmxr_term::screen_size(srv.panes[&pid].view.as_ref().unwrap().screen()),
            (6, 10)
        );
        // Output added after the resize wraps at the new 10-column width.
        add_to_view(&mut srv, pid, "0123456789abcde");
        let cm = srv.panes[&pid].copy.as_ref().unwrap();
        let texts: Vec<String> = cm
            .lines
            .iter()
            .map(|l| l.text(0, l.width()).trim_end().to_owned())
            .collect();
        assert!(
            texts.iter().any(|t| t == "0123456789") && texts.iter().any(|t| t == "abcde"),
            "expected wrapped lines at width 10, got {texts:?}"
        );
    }

    #[test]
    fn refresh_from_pane_in_view_mode_reads_view_screen() {
        let (mut srv, pid) = server_with_pane(40, 6);
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"pane content");
        add_to_view(&mut srv, pid, "view line one\nview line two");
        // Underlying pane changes while view mode is open.
        srv.panes
            .get_mut(&pid)
            .unwrap()
            .emu
            .process(b"\r\nmore pane output");

        command(&mut srv, &Ctx::owner(), pid, "refresh-from-pane", &[]).unwrap();
        let cm = srv.panes[&pid].copy.as_ref().unwrap();
        assert!(cm.view);
        let all: Vec<String> = cm
            .lines
            .iter()
            .map(|l| l.text(0, l.width()).trim_end().to_owned())
            .collect();
        assert!(
            all.iter().any(|l| l == "view line one"),
            "expected view content, got {all:?}"
        );
        assert!(
            !all.iter().any(|l| l.contains("pane")),
            "refresh-from-pane in view mode must not read the underlying pane: {all:?}"
        );
    }
}
