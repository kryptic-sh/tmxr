//! The state file's bytes, pinned: postcard encodes by position, so a
//! reordered or retyped field passes every round trip and still misreads the
//! file an older server wrote.
//!
//! Integers are varints, so the fixture's sit near their types' maxima, where
//! narrowing one stops the fixture compiling (`preset`, a `usize` kept to 32
//! bits, excepted). Widening an integer, `bool` to `u8` or `Vec` to a set
//! stops it too, but once it is adapted the digest shows no change, as for
//! `String` to `PathBuf`.

use std::mem::swap;

use super::fixture::filled_state;
use crate::state_file::{
    HEADER_LEN,
    STATE_MAGIC,
    STATE_VERSION,
    ServerState,
    encode_state_bytes,
    fnv1a_64,
    load_state_bytes,
};

const GOLDEN: u64 = 13_359_837_170_237_610_759;

#[test]
fn the_state_file_format_is_pinned() {
    let bytes = encode_state_bytes(&filled_state()).unwrap();
    assert_eq!(STATE_VERSION, 1, "update `GOLDEN` too");
    // The digest leaves the header out, so the one a format change prints
    // still holds once the version is bumped.
    let (header, body) = bytes.split_at(HEADER_LEN);
    assert_eq!(
        header,
        [&STATE_MAGIC[..], &STATE_VERSION.to_le_bytes()].concat()
    );
    let digest = fnv1a_64(body);
    assert_eq!(
        digest,
        GOLDEN,
        "state file format changed: bump STATE_VERSION, then update this test\n\
         const GOLDEN: u64 = {digest};\n\
         encoded body length: {}",
        body.len()
    );
}

#[test]
fn the_filled_state_loads_back() {
    let state = filled_state();
    let bytes = encode_state_bytes(&state).unwrap();
    assert_eq!(load_state_bytes(&bytes).unwrap(), state);
}

#[test]
fn a_state_with_no_marked_pane_loads_back() {
    let state = ServerState {
        marked: None,
        ..filled_state()
    };
    let bytes = encode_state_bytes(&state).unwrap();
    assert_eq!(load_state_bytes(&bytes).unwrap(), state);
}

/// Exchanges the values of two fields of one type, which changes the bytes
/// as exchanging their declarations would.
type Exchange = fn(&mut ServerState);

#[test]
fn exchanging_neighbouring_fields_of_one_type_changes_the_digest() {
    let exchanges: &[(&str, Exchange)] = &[
        ("next_pane, next_window", |s| {
            swap(&mut s.next_pane, &mut s.next_window);
        }),
        ("next_window, next_session", |s| {
            swap(&mut s.next_window, &mut s.next_session);
        }),
        ("global_user_options, global_window_user_options", |s| {
            swap(
                &mut s.global_user_options,
                &mut s.global_window_user_options,
            );
        }),
        ("session created, activity", |s| {
            let session = &mut s.sessions[0];
            swap(
                &mut session.created_unix_secs,
                &mut session.activity_unix_secs,
            );
        }),
        ("window name, layout", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.name, &mut window.layout);
        }),
        ("window order, last_panes", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.order, &mut window.last_panes);
        }),
        ("window cols, rows", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.cols, &mut window.rows);
        }),
        ("window rows, xpixel", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.rows, &mut window.xpixel);
        }),
        ("window xpixel, ypixel", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.xpixel, &mut window.ypixel);
        }),
        ("window bell, activity", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.bell, &mut window.activity);
        }),
        ("window activity, silence", |s| {
            let window = &mut s.windows[0];
            swap(&mut window.activity, &mut window.silence);
        }),
        ("pane id, window", |s| {
            let pane = &mut s.panes[0];
            swap(&mut pane.id, &mut pane.window);
        }),
        ("pane cols, rows", |s| {
            let pane = &mut s.panes[0];
            swap(&mut pane.cols, &mut pane.rows);
        }),
        ("pane input_off, empty", |s| {
            let pane = &mut s.panes[0];
            swap(&mut pane.input_off, &mut pane.empty);
        }),
        ("buffer name, data", |s| {
            let buffer = &mut s.buffers[0];
            swap(&mut buffer.name, &mut buffer.data);
        }),
    ];
    // Without `encode_state_bytes`, whose validation refuses some of these.
    let digest = |s: &ServerState| fnv1a_64(&postcard::to_stdvec(s).unwrap());
    let state = filled_state();
    for (fields, exchange) in exchanges {
        let mut exchanged = state.clone();
        exchange(&mut exchanged);
        assert_ne!(digest(&exchanged), digest(&state), "{fields}");
    }
}
