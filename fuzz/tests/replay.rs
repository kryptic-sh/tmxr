//! Every committed seed and regression input through its target, on
//! stable, so a crash a fuzzer found stays fixed without a fuzzer.

use std::path::Path;
use std::sync::atomic::Ordering;

#[test]
fn every_seed_and_regression_input_passes_its_target() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut ran = 0;
    for (name, target) in tmxr_fuzz::TARGETS {
        for dir in ["seeds", "regressions"] {
            let Ok(entries) = std::fs::read_dir(root.join(dir).join(name)) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                let data = std::fs::read(&path).unwrap();
                eprintln!("{}", path.display());
                target(&data);
                ran += 1;
            }
        }
    }
    // Every target has seeds, so a run that found none read the wrong place.
    assert!(ran >= tmxr_fuzz::TARGETS.len(), "ran {ran} inputs");
    // And the snapshot and state_load targets' seeds get past a refusal.
    for (what, count) in [
        ("snapshot_load never loaded", &tmxr_fuzz::LOAD_LOADED),
        (
            "snapshot_roundtrip never resumed",
            &tmxr_fuzz::ROUNDTRIP_RESUMED,
        ),
        ("state_load never loaded", &tmxr_fuzz::STATE_LOADED),
        ("modes_record never decoded", &tmxr_fuzz::MODES_DECODED),
    ] {
        assert!(count.load(Ordering::Relaxed) > 0, "{what}");
    }
}

/// A regression input's snapshot, refused, and a check that it is for the
/// reason its name says where the refusal alone cannot tell.
type Reason = (&'static str, &'static str, Option<fn(&[u8])>);

/// Each snapshot_load regression input is refused, for the reason its
/// name says: the target only returns on a refusal, so one refused for
/// another reason, or loaded, would pass it all the same.
#[test]
fn every_snapshot_load_regression_is_refused_for_its_reason() {
    let reasons: [Reason; 3] = [
        (
            "input-mark-off-the-screen",
            "invalid snapshot: the input mark is off the history or the screen",
            None,
        ),
        (
            "pending-rewrap",
            "invalid snapshot: a rewrap not taken",
            None,
        ),
        // vt1k refuses its screen, and postcard drops vt1k's message.
        (
            "rowless-alternate-cursor-moved",
            "malformed snapshot: Serde Deserialization Error",
            Some(rowless_alternate_cursor_moved),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions/snapshot_load");
    let mut checked = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let (_, why, check) = reasons
            .iter()
            .find(|(n, ..)| *n == name)
            .unwrap_or_else(|| panic!("{name} has no reason checked"));
        let data = std::fs::read(&path).unwrap();
        let [lo, hi, rest @ ..] = &data[..] else {
            panic!("{name} has no header");
        };
        let len = usize::from(u16::from_le_bytes([*lo, *hi])).min(rest.len());
        match tmxr_term::Emulator::from_snapshot(&rest[..len]) {
            Ok(_) => panic!("{name} loads"),
            Err(e) => assert_eq!(e.to_string(), *why, "{name}"),
        }
        if let Some(check) = check {
            check(&rest[..len]);
        }
        checked += 1;
    }
    assert_eq!(checked, reasons.len());
}

/// The screen of rowless-alternate-cursor-moved is 4 rows of 9, and its
/// alternate screen, never shown, keeps no rows but has its cursor moved:
/// vt1k 0.2.1 loaded it, and a resize then left that cursor past its grid.
/// vt1k serializes that grid as its size, cursor, saved cursor, rows (none),
/// scroll region, origin modes and history (none), each a byte here. Made
/// as a new grid is, and nothing else changed, the snapshot loads: it is
/// that grid vt1k refuses, where the message alone would let any other
/// refusal of vt1k's, or a screen cut short, pass.
fn rowless_alternate_cursor_moved(snapshot: &[u8]) {
    const ROWS: u8 = 4;
    const COLS: u8 = 9;
    let new = [ROWS, COLS, 0, 0, 0, 0, 0, 0, ROWS - 1, 0, 0, 0];
    let at: Vec<usize> = snapshot
        .windows(new.len())
        .enumerate()
        .filter(|(_, w)| w[..2] == new[..2] && w[6] == 0 && w[9] <= 1 && w[10] <= 1 && w[11] == 0)
        .map(|(i, _)| i)
        .collect();
    let [at] = at[..] else {
        panic!("not one rowless grid of {ROWS} by {COLS}: {at:?}");
    };
    assert_ne!(
        snapshot[at..at + new.len()],
        new,
        "the grid is a new one already"
    );
    let mut fixed = snapshot.to_vec();
    fixed[at..at + new.len()].copy_from_slice(&new);
    if let Err(e) = tmxr_term::Emulator::from_snapshot(&fixed) {
        panic!("with a new alternate grid, still refused: {e}");
    }
}

/// The snapshot_load seeds are snapshots, and a target that refuses one
/// only returns: each must load, or after a change of the format or of
/// vt1k they would all be refused unnoticed. `examples/snapshot_seeds.rs`
/// makes them again.
#[test]
fn every_snapshot_load_seed_loads() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/snapshot_load");
    let mut loaded = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        let [lo, hi, rest @ ..] = &data[..] else {
            panic!("{} has no header", path.display());
        };
        let len = usize::from(u16::from_le_bytes([*lo, *hi])).min(rest.len());
        if let Err(e) = tmxr_term::Emulator::from_snapshot(&rest[..len]) {
            panic!("{} does not load: {e}", path.display());
        }
        loaded += 1;
    }
    assert!(loaded > 0);
}

#[test]
fn every_target_has_a_binary_and_seeds() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (name, _) in tmxr_fuzz::TARGETS {
        assert!(
            root.join("fuzz_targets")
                .join(format!("{name}.rs"))
                .is_file(),
            "{name}"
        );
        let seeds = std::fs::read_dir(root.join("seeds").join(name)).map_or(0, Iterator::count);
        assert!(seeds > 0, "{name} has no seeds");
    }
}

#[test]
fn config_toml_defaults_seed_matches_defaults_toml() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let seed = std::fs::read_to_string(root.join("seeds/config_toml/defaults")).unwrap();
    let defaults =
        std::fs::read_to_string(root.join("../crates/tmxr-config/defaults.toml")).unwrap();
    assert_eq!(
        seed, defaults,
        "fuzz/seeds/config_toml/defaults drifted from crates/tmxr-config/defaults.toml"
    );
}
