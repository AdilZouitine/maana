use maana_core::{MergeError, merge};

#[test]
fn retry_across_binary_boundary() {
    let original = b"abc\0\xff";
    assert_eq!(merge(original, 3, b"\0\xffhello"), Ok(&b"hello"[..]));
    assert_eq!(merge(original, 2, b"c\0"), Ok(&[][..]));
    assert_eq!(merge(original, 3, b"\0!"), Err(MergeError::Conflict));
    assert_eq!(merge(original, 6, b"x"), Err(MergeError::Gap));
    assert_eq!(merge(original, u64::MAX, b"x"), Err(MergeError::Invalid));
}
