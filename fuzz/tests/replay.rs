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
    // And the snapshot targets' seeds get past a refusal.
    for (what, count) in [
        ("snapshot_load never loaded", &tmxr_fuzz::LOAD_LOADED),
        (
            "snapshot_roundtrip never resumed",
            &tmxr_fuzz::ROUNDTRIP_RESUMED,
        ),
    ] {
        assert!(count.load(Ordering::Relaxed) > 0, "{what}");
    }
}

/// Each snapshot_load regression input is refused, for the reason its
/// name says: the target only returns on a refusal, so one refused for
/// another reason, or loaded, would pass it all the same.
#[test]
fn every_snapshot_load_regression_is_refused_for_its_reason() {
    let reasons = [
        (
            "input-mark-off-the-screen",
            "invalid snapshot: the input mark is off the history or the screen",
        ),
        ("pending-rewrap", "invalid snapshot: a rewrap not taken"),
        // vt1k refuses its screen: an alternate screen never shown whose
        // cursor moved, which vt1k 0.2.1 loaded and a resize then left
        // past its grid. postcard drops vt1k's own message.
        (
            "rowless-alternate-cursor-moved",
            "malformed snapshot: Serde Deserialization Error",
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions/snapshot_load");
    let mut checked = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let (_, why) = reasons
            .iter()
            .find(|(n, _)| *n == name)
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
        checked += 1;
    }
    assert_eq!(checked, reasons.len());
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
