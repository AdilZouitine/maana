#[test]
fn boundary() {
    assert!(!probe::positive(i32::MIN));
    assert!(!probe::positive(0));
    assert!(probe::positive(1));
}
