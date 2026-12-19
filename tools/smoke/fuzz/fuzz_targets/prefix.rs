#![no_main]
use maana_core::merge;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&pivot, bytes)) = data.split_first() else {
        return;
    };
    let point = usize::from(pivot).min(bytes.len());
    let (prefix, block) = bytes.split_at(point);
    if block.is_empty() || block.len() > maana_core::BLOCK_LIMIT {
        return;
    }
    assert_eq!(merge(prefix, point as u64, block), Ok(block));
    assert_eq!(merge(bytes, point as u64, block), Ok(&[][..]));
    let mut changed = block.to_vec();
    changed[0] ^= 1;
    assert_eq!(
        merge(bytes, point as u64, &changed),
        Err(maana_core::MergeError::Conflict)
    );
});
