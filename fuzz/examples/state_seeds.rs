//! Generate valid seeds for `fuzz/seeds/state_load/`.
//! Run with: `cargo run --manifest-path fuzz/Cargo.toml --example state_seeds`

use std::collections::{
    BTreeMap,
    BTreeSet,
};
use std::path::{
    Path,
    PathBuf,
};

use tmxr_server::state_file::{
    SavedBuffer,
    SavedEnvEntry,
    SavedOptionValue,
    SavedPane,
    SavedSession,
    SavedSessionGroup,
    SavedWindow,
    ServerState,
    encode_state_bytes,
};

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/state_load");
    std::fs::create_dir_all(&dir).unwrap();

    let empty = ServerState {
        instance_id: 1,
        holder_token: [0; 16],
        next_pane: 0,
        next_window: 0,
        next_session: 0,
        next_spawn: 0,
        next_buffer: 0,
        next_pipe: 0,
        global_env: Vec::new(),
        global_hooks: BTreeMap::new(),
        global_user_options: BTreeMap::new(),
        global_window_user_options: BTreeMap::new(),
        sessions: Vec::new(),
        groups: Vec::new(),
        windows: Vec::new(),
        panes: Vec::new(),
        marked: None,
        buffers: Vec::new(),
    };
    std::fs::write(dir.join("empty"), encode_state_bytes(&empty).unwrap()).unwrap();

    let single = ServerState {
        instance_id: 0x1234_5678_9abc_def0,
        holder_token: [0x42; 16],
        next_pane: 2,
        next_window: 2,
        next_session: 2,
        next_spawn: 3,
        next_buffer: 1,
        next_pipe: 1,
        global_env: vec![SavedEnvEntry {
            name: "EDITOR".into(),
            value: Some("vi".into()),
            hidden: false,
        }],
        global_hooks: BTreeMap::from([("session-created".into(), vec!["display hi".into()])]),
        global_user_options: BTreeMap::from([("@g".into(), "1".into())]),
        global_window_user_options: BTreeMap::new(),
        sessions: vec![SavedSession {
            id: 0,
            name: "main".into(),
            windows: BTreeMap::from([(0, 0)]),
            current: 0,
            stack: Vec::new(),
            cwd: PathBuf::from("/tmp"),
            env: vec![SavedEnvEntry {
                name: "FOO".into(),
                value: Some("bar".into()),
                hidden: false,
            }],
            user_options: BTreeMap::from([("@s".into(), "v".into())]),
            options: BTreeMap::from([(
                "status-left".into(),
                SavedOptionValue::Scalar("[s]".into()),
            )]),
            hooks: BTreeMap::new(),
            created_unix_secs: 1_700_000_000,
            activity_unix_secs: 1_700_000_000,
            last_attached_unix_secs: None,
        }],
        groups: vec![SavedSessionGroup {
            name: "grp".into(),
            sessions: vec![0],
            windows: BTreeMap::from([(0, 0)]),
        }],
        windows: vec![SavedWindow {
            id: 0,
            name: "sh".into(),
            layout: r#"{"V":2,"L":{"t":"p","w":80,"h":24,"x":0,"y":0,"a":true,"i":0,"I":"%0"}}"#
                .into(),
            order: vec![0],
            active: 0,
            last_panes: Vec::new(),
            zoomed: false,
            cols: 80,
            rows: 24,
            xpixel: 8,
            ypixel: 16,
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
            id: 0,
            window: 0,
            spawn_id: 0,
            argv: vec!["/bin/sh".into()],
            start_cwd: PathBuf::from("/tmp"),
            title: Some("sh".into()),
            cols: 80,
            rows: 24,
            dead: None,
            dead_time_unix_secs: None,
            dead_signal: None,
            input_off: false,
            empty: false,
            holder_endpoint: Some("/tmp/tmxr-1000/h-0000000000000000-0".into()),
            snapshot_seq: Some(42),
            user_options: BTreeMap::new(),
            options: BTreeMap::new(),
            hooks: BTreeMap::new(),
        }],
        marked: Some(0),
        buffers: vec![SavedBuffer {
            name: "buffer0".into(),
            data: "hello".into(),
            automatic: true,
            created_unix_secs: 1_700_000_000,
        }],
    };
    std::fs::write(
        dir.join("single_pane"),
        encode_state_bytes(&single).unwrap(),
    )
    .unwrap();
}
