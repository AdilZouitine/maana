#![no_main]

libfuzzer_sys::fuzz_target!(|n: i32| {
    assert_eq!(probe::positive(n), n.signum() == 1);
});
