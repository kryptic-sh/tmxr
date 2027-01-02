//! Every option value as the state file spells it. The file stores what
//! `show()` prints, and a restore drops a spelling it cannot read without a
//! word.

use std::collections::BTreeMap;

use tmxr_config::{
    AlertAction,
    BoxLines,
    ClockModeStyle,
    CursorStyle,
    DestroyUnattached,
    DetachOnDestroy,
    MessageLine,
    ModeKeys,
    OwnOptions,
    OwnSessionOptions,
    PaneIndicators,
    PaneLines,
    PaneStatus,
    RemainOnExit,
    ScrollbarPosition,
    Scrollbars,
    SessionOptions,
    StatusJustify,
    StatusLines,
    StatusPosition,
    Visual,
    WindowOptions,
    WindowSize,
};

use crate::state_file::{
    SavedOptionValue,
    restore_own_options,
    restore_own_session_options,
    save_own_options,
    save_own_session_options,
};

/// What one kind of option value can be spelled.
#[derive(Clone, Copy)]
struct Kind {
    spellings: &'static [&'static str],
    /// A choice's names as its error message lists them, which the spellings
    /// must match. The list is written by hand beside the type: a choice added
    /// to `parse` and `as_str` but not to it passes unnoticed.
    names: Option<&'static str>,
}

const fn open(spellings: &'static [&'static str]) -> Kind {
    Kind {
        spellings,
        names: None,
    }
}

const fn choice(names: &'static str, spellings: &'static [&'static str]) -> Kind {
    Kind {
        spellings,
        names: Some(names),
    }
}

const FLAG: Kind = open(&["off", "on"]);
const U16: Kind = open(&["0", "65535"]);
const U32: Kind = open(&["0", "4294967295"]);
const U64: Kind = open(&["0", "18446744073709551615"]);
// `usize`, kept to what every target holds.
const USIZE: Kind = open(&["0", "4294967295"]);
const TEXT: Kind = open(&[
    "",
    "plain",
    " two  words, and more ",
    "a\\b \"c\" 'd' $e ~f; #g",
    "first\nsecond\tthird",
    "ünï ⌁",
]);
const FORMAT: Kind = open(&["", "#{pane_index}:#{?pane_active,#[reverse],} %H:%M"]);
const STYLE: Kind = open(&["", "default", "bg=#101010,fg=colour255,bold,width=1"]);
const COLOUR: Kind = open(&["", "default", "none", "brightred", "colour255", "#a1b2c3"]);
const KEY: Kind = open(&["None", "C-b", "C-Space", "M-Left", "\\", "\""]);
const SIZE: Kind = open(&["80", "50%"]);
const SHELL: Kind = open(&["", "/bin/zsh", "C:\\Windows\\System32\\cmd.exe"]);
/// An array set whole, as `show()` joins its items.
const LIST: Kind = open(&["", "one", "DISPLAY SSH_*"]);

const ALERT: Kind = choice(AlertAction::NAMES, &["any", "none", "current", "other"]);
const BOX_LINES: Kind = choice(
    BoxLines::NAMES,
    &[
        "single", "rounded", "double", "heavy", "simple", "padded", "none",
    ],
);
const CLOCK: Kind = choice(
    ClockModeStyle::NAMES,
    &["12", "24", "12-with-seconds", "24-with-seconds"],
);
const CURSOR: Kind = choice(
    CursorStyle::NAMES,
    &[
        "default",
        "blinking-block",
        "block",
        "blinking-underline",
        "underline",
        "blinking-bar",
        "bar",
    ],
);
const DESTROY: Kind = choice(
    DestroyUnattached::NAMES,
    &["off", "on", "keep-last", "keep-group"],
);
const DETACH: Kind = choice(
    DetachOnDestroy::NAMES,
    &["off", "on", "no-detached", "previous", "next"],
);
const INDICATORS: Kind = choice(PaneIndicators::NAMES, &["off", "colour", "arrows", "both"]);
const JUSTIFY: Kind = choice(
    StatusJustify::NAMES,
    &["left", "centre", "right", "absolute-centre"],
);
const MESSAGE_LINE: Kind = choice(MessageLine::NAMES, &["0", "1", "2", "3", "4"]);
const MODE_KEYS: Kind = choice(ModeKeys::NAMES, &["vi", "emacs"]);
const PANE_LINES: Kind = choice(
    PaneLines::NAMES,
    &["single", "double", "heavy", "simple", "number", "spaces"],
);
const PANE_STATUS: Kind = choice(PaneStatus::NAMES, &["off", "top", "bottom"]);
const REMAIN: Kind = choice(RemainOnExit::NAMES, &["off", "on", "failed"]);
const SCROLLBARS: Kind = choice(Scrollbars::NAMES, &["off", "modal", "on", "auto-hide"]);
const SCROLLBAR_SIDE: Kind = choice(ScrollbarPosition::NAMES, &["right", "left"]);
const STATUS_LINES: Kind = choice(StatusLines::NAMES, &["off", "on", "2", "3", "4", "5"]);
const STATUS_POSITION: Kind = choice(StatusPosition::NAMES, &["top", "bottom"]);
const VISUAL: Kind = choice(Visual::NAMES, &["off", "on", "both"]);
const WINDOW_SIZE: Kind = choice(
    WindowSize::NAMES,
    &["largest", "smallest", "manual", "latest"],
);

const SESSION: &[(&str, Kind)] = &[
    ("activity-action", ALERT),
    ("assume-paste-time", U64),
    ("base-index", U32),
    ("bell-action", ALERT),
    ("default-command", TEXT),
    ("default-shell", SHELL),
    ("default-size", TEXT),
    ("destroy-unattached", DESTROY),
    ("detach-on-destroy", DETACH),
    ("display-panes-active-colour", COLOUR),
    ("display-panes-colour", COLOUR),
    ("display-panes-time", U64),
    ("display-time", U64),
    ("history-limit", USIZE),
    ("key-table", TEXT),
    ("lock-after-time", U64),
    ("lock-command", TEXT),
    ("message-command-style", STYLE),
    ("message-line", MESSAGE_LINE),
    ("message-style", STYLE),
    ("mouse", FLAG),
    ("prefix", KEY),
    ("prefix2", KEY),
    ("renumber-windows", FLAG),
    ("repeat-time", U64),
    ("set-titles", FLAG),
    ("set-titles-string", FORMAT),
    ("silence-action", ALERT),
    ("status", STATUS_LINES),
    ("status-bg", COLOUR),
    ("status-fg", COLOUR),
    ("status-format", LIST),
    ("status-interval", U64),
    ("status-justify", JUSTIFY),
    ("status-keys", MODE_KEYS),
    ("status-left", FORMAT),
    ("status-left-length", U16),
    ("status-left-style", STYLE),
    ("status-position", STATUS_POSITION),
    ("status-right", FORMAT),
    ("status-right-length", U16),
    ("status-right-style", STYLE),
    ("status-style", STYLE),
    ("update-environment", LIST),
    ("visual-activity", VISUAL),
    ("visual-bell", VISUAL),
    ("visual-silence", VISUAL),
    ("word-separators", TEXT),
];

const WINDOW: &[(&str, Kind)] = &[
    ("aggressive-resize", FLAG),
    ("allow-passthrough", FLAG),
    ("allow-rename", FLAG),
    ("allow-set-title", FLAG),
    ("alternate-screen", FLAG),
    ("automatic-rename", FLAG),
    ("automatic-rename-format", FORMAT),
    ("clock-mode-colour", COLOUR),
    ("clock-mode-style", CLOCK),
    ("copy-mode-current-match-style", STYLE),
    ("copy-mode-mark-style", STYLE),
    ("copy-mode-match-style", STYLE),
    ("copy-mode-position-format", FORMAT),
    ("copy-mode-position-style", STYLE),
    ("copy-mode-selection-style", STYLE),
    ("cursor-colour", COLOUR),
    ("cursor-style", CURSOR),
    ("fill-character", TEXT),
    ("main-pane-height", SIZE),
    ("main-pane-width", SIZE),
    ("menu-border-lines", BOX_LINES),
    ("menu-border-style", STYLE),
    ("menu-selected-style", STYLE),
    ("menu-style", STYLE),
    ("mode-keys", MODE_KEYS),
    ("mode-style", STYLE),
    ("monitor-activity", FLAG),
    ("monitor-bell", FLAG),
    ("monitor-silence", U64),
    ("other-pane-height", SIZE),
    ("other-pane-width", SIZE),
    ("pane-active-border-style", STYLE),
    ("pane-base-index", U16),
    ("pane-border-format", FORMAT),
    ("pane-border-indicators", INDICATORS),
    ("pane-border-lines", PANE_LINES),
    ("pane-border-status", PANE_STATUS),
    ("pane-border-style", STYLE),
    ("pane-scrollbars", SCROLLBARS),
    ("pane-scrollbars-position", SCROLLBAR_SIDE),
    ("pane-scrollbars-style", STYLE),
    ("pane-scrollbars-timeout", U64),
    ("pane-status-current-style", STYLE),
    ("pane-status-style", STYLE),
    ("popup-border-lines", BOX_LINES),
    ("popup-border-style", STYLE),
    ("popup-style", STYLE),
    ("remain-on-exit", REMAIN),
    ("remain-on-exit-format", FORMAT),
    ("session-status-current-style", STYLE),
    ("session-status-style", STYLE),
    ("synchronize-panes", FLAG),
    ("window-active-style", STYLE),
    ("window-pane-current-status-format", FORMAT),
    ("window-pane-status-format", FORMAT),
    ("window-size", WINDOW_SIZE),
    ("window-status-activity-style", STYLE),
    ("window-status-bell-style", STYLE),
    ("window-status-current-format", FORMAT),
    ("window-status-current-style", STYLE),
    ("window-status-format", FORMAT),
    ("window-status-last-style", STYLE),
    ("window-status-separator", TEXT),
    ("window-status-style", STYLE),
    ("window-style", STYLE),
    ("wrap-search", FLAG),
];

#[test]
fn every_option_has_its_spellings_listed() {
    let names = |rows: &[(&'static str, Kind)]| rows.iter().map(|r| r.0).collect::<Vec<_>>();
    assert_eq!(names(SESSION), SessionOptions::NAMES);
    assert_eq!(names(WINDOW), WindowOptions::NAMES);
    for (name, kind) in SESSION.iter().chain(WINDOW) {
        let Some(listed) = kind.names else {
            continue;
        };
        let listed = listed.replace(" or ", ", ");
        let mut listed: Vec<&str> = listed.split(", ").collect();
        let mut spellings = kind.spellings.to_vec();
        listed.sort_unstable();
        spellings.sort_unstable();
        assert_eq!(spellings, listed, "{name}");
    }
}

#[test]
fn every_session_option_value_survives_the_state_file_as_spelled() {
    let inherited = tmxr_config::defaults().session;
    for &(name, kind) in SESSION {
        for &spelling in kind.spellings {
            let mut global = inherited.clone();
            global.set(name, Some(spelling), false).unwrap();
            assert_eq!(global.show(name).as_deref(), Some(spelling), "{name}");

            let mut own = OwnSessionOptions::default();
            own.set(name, Some(spelling), false, &inherited).unwrap();
            assert_eq!(own.show(name).as_deref(), Some(spelling), "{name}");
            let saved = save_own_session_options(&own);
            let restored = restore_own_session_options(&saved, &BTreeMap::new(), &inherited);
            assert_eq!(restored, own, "{name} = {spelling:?}");
        }
    }
}

/// Windows and panes share one table of overrides and one restore.
#[test]
fn every_window_and_pane_option_value_survives_the_state_file_as_spelled() {
    let inherited = tmxr_config::defaults().window;
    for &(name, kind) in WINDOW {
        for &spelling in kind.spellings {
            let mut global = inherited.clone();
            global.set(name, Some(spelling), false).unwrap();
            assert_eq!(global.show(name).as_deref(), Some(spelling), "{name}");

            let mut own = OwnOptions::default();
            own.set(name, Some(spelling), false, &inherited).unwrap();
            assert_eq!(own.show(name).as_deref(), Some(spelling), "{name}");
            let saved = save_own_options(&own);
            let restored = restore_own_options(&saved, &BTreeMap::new(), &inherited);
            assert_eq!(restored, own, "{name} = {spelling:?}");
        }
    }
}

/// An array is saved by item, so gaps, empty items and the separators of a
/// whole set stay as they are.
#[test]
fn an_arrays_items_survive_the_state_file_by_index() {
    let inherited = tmxr_config::defaults().session;
    for name in ["status-format", "update-environment"] {
        let mut own = OwnSessionOptions::default();
        for (index, item) in [(0, "two words, one item"), (3, ""), (7, "last")] {
            own.set_item(name, index, item, false, &inherited).unwrap();
        }
        assert_eq!(
            own.show(name).as_deref(),
            Some("two words, one item  last"),
            "{name}"
        );
        let saved = save_own_session_options(&own);
        let items = BTreeMap::from([
            (0, "two words, one item".to_owned()),
            (3, String::new()),
            (7, "last".to_owned()),
        ]);
        assert_eq!(
            saved,
            BTreeMap::from([(name.to_owned(), SavedOptionValue::Array(items))])
        );
        let restored = restore_own_session_options(&saved, &BTreeMap::new(), &inherited);
        assert_eq!(restored, own, "{name}");
    }
}

#[test]
fn user_option_values_survive_the_state_file() {
    let session = tmxr_config::defaults().session;
    let window = tmxr_config::defaults().window;
    // The map `capture_state` makes of an object's user options.
    fn saved<'a>(user: impl Iterator<Item = (&'a str, &'a str)>) -> BTreeMap<String, String> {
        user.map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    }
    for &value in TEXT.spellings {
        let expected = BTreeMap::from([("@name".to_owned(), value.to_owned())]);

        let mut own = OwnSessionOptions::default();
        own.set("@name", Some(value), false, &session).unwrap();
        let user = saved(own.user());
        assert_eq!(user, expected);
        let restored = restore_own_session_options(&BTreeMap::new(), &user, &session);
        assert_eq!(restored, own, "{value:?}");

        let mut own = OwnOptions::default();
        own.set("@name", Some(value), false, &window).unwrap();
        let user = saved(own.user());
        assert_eq!(user, expected);
        let restored = restore_own_options(&BTreeMap::new(), &user, &window);
        assert_eq!(restored, own, "{value:?}");
    }
}
