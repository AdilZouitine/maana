//! Operations on the durable byte prefix of one session.

pub const BLOCK_LIMIT: usize = 1 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MergeError {
    Gap,
    Conflict,
    Invalid,
}

/// Validate every overlapping byte and return only the uncommitted suffix.
/// The caller must serialize concurrent mutations through its commit.
pub fn merge<'a>(existing: &[u8], offset: u64, block: &'a [u8]) -> Result<&'a [u8], MergeError> {
    if block.is_empty()
        || block.len() > BLOCK_LIMIT
        || offset > i64::MAX as u64 - block.len() as u64
    {
        return Err(MergeError::Invalid);
    }
    if offset > existing.len() as u64 {
        return Err(MergeError::Gap);
    }
    let rest = &existing[offset as usize..];
    let overlap = rest.len().min(block.len());
    if rest[..overlap] != block[..overlap] {
        return Err(MergeError::Conflict);
    }
    Ok(&block[overlap..])
}
