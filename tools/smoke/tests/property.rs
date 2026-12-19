use proptest::prelude::*;

proptest! {
    #[test]
    fn monotonic(x in any::<i32>(), y in any::<i32>()) {
        prop_assert!(!probe::positive(x.min(y)) || probe::positive(x.max(y)));
    }
}

#[test]
fn replay() {
    for chunk in include_bytes!("../corpus/sign").chunks_exact(4) {
        let n = i32::from_le_bytes(chunk.try_into().unwrap());
        assert_eq!(probe::positive(n), n.signum() == 1);
    }
}
