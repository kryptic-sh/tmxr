#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| tmxr_fuzz::replay_has_no_effects(data));
