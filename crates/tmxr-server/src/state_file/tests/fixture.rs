//! A [`ServerState`] with every field filled, neighbouring fields of one type
//! holding different values, and every optional field both set and unset
//! somewhere but `marked`, which has a test of its own. Integers sit near
//! their types' maxima, where validation allows.
//!
//! Every struct is a full literal, so a new field does not compile until it
//! has a value here. Nothing comes from the clock, the process or the OS, the
//! maps are ordered, and the paths are literal text, which serde writes as it
//! stands on every system.

use std::collections::{
    BTreeMap,
    BTreeSet,
};
use std::path::PathBuf;

use crate::hooks::HookTable;
use crate::state_file::{
    SavedBuffer,
    SavedEnvEntry,
    SavedOptionValue,
    SavedPane,
    SavedSession,
    SavedSessionGroup,
    SavedWindow,
    ServerState,
};

// Below `next_session`, `next_window` and `next_pane`.
const SESSION_A: u32 = u32::MAX - 5;
const SESSION_B: u32 = u32::MAX - 4;
const WINDOW_A: u32 = u32::MAX - 7;
const WINDOW_B: u32 = u32::MAX - 6;
const PANE_A: u32 = u32::MAX - 14;
const PANE_B: u32 = u32::MAX - 13;
const PANE_C: u32 = u32::MAX - 12;
const PANE_D: u32 = u32::MAX - 11;
const PANE_E: u32 = u32::MAX - 10;

// JSON layouts, as `layout::dump` writes them: the older string form holds
// no pane id above `u16::MAX`. Their ids are the constants above; their
// sizes are not the windows' (roots 120x40 and 90x25).
const LAYOUT_A: &str = r#"{"V":2,"L":{"t":"h","w":120,"h":40,"x":0,"y":0,"c":[{"t":"p","w":60,"h":40,"x":0,"y":0,"l":0,"i":1,"I":"%4294967281"},{"t":"v","w":59,"h":40,"x":61,"y":0,"c":[{"t":"p","w":59,"h":20,"x":61,"y":0,"a":true,"i":2,"I":"%4294967282"},{"t":"p","w":59,"h":19,"x":61,"y":21,"l":1,"i":0,"I":"%4294967283"}]}]}}"#;
const OLD_LAYOUT_A: &str = r#"{"V":2,"L":{"t":"h","w":120,"h":40,"x":0,"y":0,"c":[{"t":"p","w":60,"h":40,"x":0,"y":0,"l":0,"i":1,"I":"%4294967281"},{"t":"p","w":59,"h":40,"x":61,"y":0,"a":true,"i":2,"I":"%4294967282"}]}}"#;
const LAYOUT_B: &str = r#"{"V":2,"L":{"t":"h","w":90,"h":25,"x":0,"y":0,"c":[{"t":"p","w":45,"h":25,"x":0,"y":0,"a":true,"i":1,"I":"%4294967284"},{"t":"p","w":44,"h":25,"x":46,"y":0,"l":0,"i":0,"I":"%4294967285"}]}}"#;

pub(super) fn filled_state() -> ServerState {
    ServerState {
        instance_id: 0xfedc_ba98_7654_3210,
        holder_token: [
            0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd,
            0xfe, 0xff,
        ],
        next_pane: u32::MAX,
        next_window: u32::MAX - 1,
        next_session: u32::MAX - 2,
        next_spawn: u64::MAX,
        next_buffer: u32::MAX - 3,
        next_pipe: u64::MAX - 1,
        global_env: env("global"),
        global_hooks: hooks("global"),
        global_user_options: strings("@global"),
        global_window_user_options: strings("@global-window"),
        sessions: vec![
            session(
                SESSION_A,
                "work",
                [(u32::MAX - 1, WINDOW_A), (u32::MAX, WINDOW_B)],
                u32::MAX - 1,
                u32::MAX,
            ),
            // Never attached.
            SavedSession {
                last_attached_unix_secs: None,
                ..session(
                    SESSION_B,
                    "side",
                    [(u32::MAX - 3, WINDOW_A), (u32::MAX - 2, WINDOW_B)],
                    u32::MAX - 2,
                    u32::MAX - 3,
                )
            },
        ],
        groups: vec![SavedSessionGroup {
            name: "pair".into(),
            sessions: vec![SESSION_B, SESSION_A],
            windows: BTreeMap::from([(u32::MAX - 1, WINDOW_A), (u32::MAX, WINDOW_B)]),
        }],
        windows: vec![
            window(
                WINDOW_A,
                LAYOUT_A,
                Some(OLD_LAYOUT_A),
                vec![PANE_C, PANE_A, PANE_B],
                PANE_B,
                vec![PANE_A, PANE_C],
            ),
            window(
                WINDOW_B,
                LAYOUT_B,
                None,
                vec![PANE_E, PANE_D],
                PANE_D,
                vec![PANE_E],
            ),
        ],
        panes: vec![
            exited(pane(PANE_A, WINDOW_A, u64::MAX - 5), u32::MAX),
            killed(pane(PANE_B, WINDOW_A, u64::MAX - 4), i32::MAX),
            // Still running.
            pane(PANE_C, WINDOW_A, u64::MAX - 3),
            exited(pane(PANE_D, WINDOW_B, u64::MAX - 2), u32::MAX - 1),
            // Running with no title, holder or snapshot.
            SavedPane {
                title: None,
                holder_endpoint: None,
                snapshot_seq: None,
                ..pane(PANE_E, WINDOW_B, u64::MAX - 1)
            },
        ],
        marked: Some(PANE_C),
        buffers: vec![SavedBuffer {
            name: "buffer0".into(),
            data: "copied\ntext".into(),
            automatic: true,
            created_unix_secs: u64::MAX - 6,
        }],
    }
}

/// A variable with a value, one removed and a hidden one.
fn env(prefix: &str) -> Vec<SavedEnvEntry> {
    vec![
        SavedEnvEntry {
            name: format!("{prefix}_SET"),
            value: Some("value".into()),
            hidden: false,
        },
        SavedEnvEntry {
            name: format!("{prefix}_REMOVED"),
            value: None,
            hidden: false,
        },
        SavedEnvEntry {
            name: format!("{prefix}_HIDDEN"),
            value: Some("secret".into()),
            hidden: true,
        },
    ]
}

fn hooks(prefix: &str) -> HookTable {
    HookTable::from([(
        format!("{prefix}-hook"),
        vec!["display one".into(), "display two".into()],
    )])
}

fn strings(prefix: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(format!("{prefix}-name"), format!("{prefix}-value"))])
}

/// Both [`SavedOptionValue`] variants.
fn options(prefix: &str) -> BTreeMap<String, SavedOptionValue> {
    BTreeMap::from([
        (
            format!("{prefix}-scalar"),
            SavedOptionValue::Scalar("on".into()),
        ),
        (
            format!("{prefix}-array"),
            SavedOptionValue::Array(BTreeMap::from([
                (0, "first".into()),
                (u32::MAX, "last".into()),
            ])),
        ),
    ])
}

fn session(id: u32, name: &str, windows: [(u32, u32); 2], current: u32, last: u32) -> SavedSession {
    SavedSession {
        id,
        name: name.into(),
        windows: BTreeMap::from(windows),
        current,
        stack: vec![last],
        cwd: PathBuf::from("/srv/session"),
        env: env("session"),
        user_options: strings("@session"),
        options: options("session"),
        hooks: hooks("session"),
        created_unix_secs: u64::MAX - 7,
        activity_unix_secs: u64::MAX - 8,
        last_attached_unix_secs: Some(u64::MAX - 9),
    }
}

fn window(
    id: u32,
    layout: &str,
    old_layout: Option<&str>,
    order: Vec<u32>,
    active: u32,
    last_panes: Vec<u32>,
) -> SavedWindow {
    SavedWindow {
        id,
        name: "editor".into(),
        layout: layout.into(),
        order,
        active,
        last_panes,
        zoomed: true,
        cols: u16::MAX,
        rows: u16::MAX - 1,
        xpixel: u16::MAX - 2,
        ypixel: u16::MAX - 3,
        // A `usize`, kept to what every target holds.
        preset: 4_294_967_290,
        old_layout: old_layout.map(str::to_owned),
        bell: BTreeSet::from([SESSION_A]),
        activity: BTreeSet::from([SESSION_B]),
        silence: BTreeSet::from([SESSION_A, SESSION_B]),
        user_options: strings("@window"),
        options: options("window"),
        hooks: hooks("window"),
    }
}

/// A running pane.
fn pane(id: u32, window: u32, spawn_id: u64) -> SavedPane {
    SavedPane {
        id,
        window,
        spawn_id,
        argv: vec!["/bin/sh".into(), "-l".into()],
        start_cwd: PathBuf::from("/srv/pane"),
        title: Some("title".into()),
        cols: u16::MAX - 4,
        rows: u16::MAX - 5,
        dead: None,
        dead_time_unix_secs: None,
        dead_signal: None,
        input_off: true,
        empty: false,
        holder_endpoint: Some("/run/tmxr/holder".into()),
        snapshot_seq: Some(u64::MAX - 10),
        user_options: strings("@pane"),
        options: options("pane"),
        hooks: hooks("pane"),
    }
}

/// `pane` after its program exited with `status`.
fn exited(pane: SavedPane, status: u32) -> SavedPane {
    SavedPane {
        dead: Some(Some(status)),
        dead_time_unix_secs: Some(u64::MAX - 11),
        ..pane
    }
}

/// `pane` after its program was killed by `signal`.
fn killed(pane: SavedPane, signal: i32) -> SavedPane {
    SavedPane {
        dead: Some(None),
        dead_time_unix_secs: Some(u64::MAX - 12),
        dead_signal: Some(signal),
        ..pane
    }
}
