use maana_core::{MergeError::*, merge};
use proptest::prelude::*;

#[test]
fn rejects_divergence_and_gaps() {
    assert_eq!(merge(b"abc", 4, b"x"), Err(Gap));
    assert_eq!(merge(b"abc", 1, b"bx"), Err(Conflict));
    assert_eq!(merge(b"abc", 1, b""), Err(Invalid));
    assert_eq!(merge(b"abc", 1, b"bcd"), Ok(&b"d"[..]));
    assert_eq!(merge(b"abc", 1, b"b"), Ok(&b""[..]));
}

proptest! {
    #[test]
    fn replay_after_concurrent_append(prefix in any::<Vec<u8>>(), block in prop::collection::vec(any::<u8>(),1..256),tail in any::<Vec<u8>>()){
        let offset=prefix.len() as u64;
        prop_assert_eq!(merge(&prefix,offset,&block),Ok(block.as_slice()));
        let current=[prefix.as_slice(),&block,&tail].concat();
        prop_assert_eq!(merge(&current,offset,&block),Ok(&[][..]));
    }
}

#[test]
fn rejects_impossible_bounds() {
    assert_eq!(maana_core::BLOCK_LIMIT, 1_048_576);
    assert_eq!(merge(b"", i64::MAX as u64 - 1, b"x"), Err(Gap));
    assert_eq!(merge(b"", i64::MAX as u64 - 2, b"xy"), Err(Gap));
    assert_eq!(merge(b"", i64::MAX as u64, b"x"), Err(Invalid));
    assert_eq!(
        merge(b"", 0, &vec![0; maana_core::BLOCK_LIMIT + 1]),
        Err(Invalid)
    );
    let full = vec![0; maana_core::BLOCK_LIMIT];
    assert_eq!(merge(b"", 0, &full), Ok(full.as_slice()));
}
