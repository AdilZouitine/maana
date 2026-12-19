use super::*;
use axum::{body::Bytes, extract::Path};
use maana_core::{BLOCK_LIMIT, MergeError, merge};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    provider: String,
    native_id: String,
    repo: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    provider: String,
    native_id: String,
    repo: String,
    offset: String,
    version: u8,
}

enum Entry {
    Absent,
    Dead,
    Live(String, i64),
}

async fn lookup(tx: &mut Tx, uid: i64, k: &Key) -> Result<Entry> {
    if !matches!(k.provider.as_str(), "cursor" | "codex" | "claude")
        || [&k.native_id, &k.repo]
            .into_iter()
            .any(|s| s.trim().is_empty() || s.len() > 512 || s.chars().any(char::is_control))
    {
        return Err(INVALID);
    }
    if sqlx::query("SELECT 1 FROM tombstones WHERE uid=$1 AND provider=$2 AND native_id=$3")
        .bind(uid)
        .bind(&k.provider)
        .bind(&k.native_id)
        .fetch_optional(&mut **tx)
        .await?
        .is_some()
    {
        return Ok(Entry::Dead);
    }
    let row:Option<(String,String,i64)>=sqlx::query_as("SELECT sid,repo,size FROM catalog JOIN sessions USING(sid,uid) WHERE uid=$1 AND provider=$2 AND native_id=$3").bind(uid).bind(&k.provider).bind(&k.native_id).fetch_optional(&mut **tx).await?;
    match row {
        Some((id, repo, size)) if repo == k.repo => Ok(Entry::Live(id, size)),
        Some(_) => Err(CONFLICT),
        None => Ok(Entry::Absent),
    }
}

pub(super) async fn inspect(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Json(key): Json<Key>,
) -> Reply {
    let (mut tx, uid) = member(&pool, &headers, false).await?;
    let data = match lookup(&mut tx, uid, &key).await? {
        Entry::Absent => json!({"status":"ABSENT","end":"0"}),
        Entry::Dead => json!({"status":"DELETED","end":"0"}),
        Entry::Live(id, end) => {
            let mut hash = Sha256::new();
            for start in (0..end).step_by(BLOCK_LIMIT) {
                hash.update(
                    range(&mut tx, &id, start, (start + BLOCK_LIMIT as i64).min(end)).await?,
                );
            }
            json!({"status":"LIVE","id":id,"end":end.to_string(),"sha256":format!("{:x}",hash.finalize())})
        }
    };
    Ok(Json(data))
}

// Fetch just the overlapping chunks. A short read means a broken durable prefix.
pub(super) async fn range(tx: &mut Tx, id: &str, start: i64, end: i64) -> Result<Vec<u8>> {
    if end == start {
        return Ok(Vec::new());
    }
    let rows:Vec<(i64,Vec<u8>)>=sqlx::query_as("SELECT byte_offset,payload FROM chunks WHERE sid=$1 AND byte_offset >= $2-1048576::bigint AND byte_offset<$3 AND byte_offset+octet_length(payload)>$2 ORDER BY byte_offset").bind(id).bind(start).bind(end).fetch_all(&mut **tx).await?;
    let mut data = Vec::new();
    let mut pos = start;
    for (offset, block) in rows {
        let lo = (start - offset).max(0);
        if offset + lo != pos {
            return Err(BUSY);
        }
        let hi = (end - offset).min(block.len() as i64);
        data.extend_from_slice(block.get(lo as usize..hi as usize).ok_or(BUSY)?);
        pos = offset + hi;
    }
    if pos != end {
        return Err(BUSY);
    }
    Ok(data)
}

async fn create(tx: &mut Tx, uid: i64, key: &Key) -> Result<String> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO sessions(uid,provider,native_id) VALUES($1,$2,$3) RETURNING sid",
    )
    .bind(uid)
    .bind(&key.provider)
    .bind(&key.native_id)
    .fetch_one(&mut **tx)
    .await?;
    let rid:i64=sqlx::query_scalar("INSERT INTO repositories(canonical_ref) VALUES($1) ON CONFLICT(canonical_ref) DO UPDATE SET canonical_ref=excluded.canonical_ref RETURNING rid").bind(&key.repo).fetch_one(&mut **tx).await?;
    sqlx::query("INSERT INTO session_repository VALUES($1,$2)")
        .bind(&id)
        .bind(rid)
        .execute(&mut **tx)
        .await?;
    Ok(id)
}

fn decode(bytes: &[u8]) -> Result<(Key, i64, &[u8])> {
    let (len, rest) = bytes.split_first_chunk::<4>().ok_or(INVALID)?;
    let n = u32::from_be_bytes(*len) as usize;
    let (header, block) = rest.split_at_checked(n).ok_or(INVALID)?;
    if n > 8192 || block.len() > BLOCK_LIMIT {
        return Err(Failure(
            StatusCode::PAYLOAD_TOO_LARGE,
            "TOO_LARGE",
            "Reduce block size",
        ));
    }
    let Header {
        provider,
        native_id,
        repo,
        offset,
        version,
    } = serde_json::from_slice(header).map_err(|_| INVALID)?;
    if version != 1 || !offset.bytes().all(|b| b.is_ascii_digit()) || block.is_empty() {
        return Err(INVALID);
    }
    let start = offset.parse::<i64>().map_err(|_| INVALID)?;
    start.checked_add(block.len() as i64).ok_or(INVALID)?;
    Ok((
        Key {
            provider,
            native_id,
            repo,
        },
        start,
        block,
    ))
}

pub(super) async fn append(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response> {
    let (mut tx, uid) = member(&pool, &headers, true).await?;
    let (key, start, block) = decode(&bytes)?;
    let (id, end) = match lookup(&mut tx, uid, &key).await? {
        Entry::Dead => {
            return Err(Failure(
                StatusCode::GONE,
                "DELETED",
                "Remove local selection",
            ));
        }
        Entry::Absent => (create(&mut tx, uid, &key).await?, 0),
        Entry::Live(id, end) => (id, end),
    };
    if start > end {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({"code":"GAP","end":end.to_string(),"message":"Retry from committed end"})),
        )
            .into_response());
    }
    let overlap = range(&mut tx, &id, start, (start + block.len() as i64).min(end)).await?;
    let suffix = merge(&overlap, 0, block).map_err(merge_failure)?;
    let next = end + suffix.len() as i64;
    let status = if suffix.is_empty() {
        "ALREADY_COMMITTED"
    } else {
        sqlx::query("INSERT INTO chunks VALUES($1,$2,$3)")
            .bind(&id)
            .bind(end)
            .bind(suffix)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO activity(sid,size) VALUES($1,$2) ON CONFLICT(sid) DO UPDATE SET observed_at=excluded.observed_at,size=excluded.size").bind(&id).bind(next).execute(&mut *tx).await?;
        search::index(&mut tx, &id, end, suffix).await?;
        "COMMITTED"
    };
    tx.commit().await?;
    Ok(Json(json!({"status":status,"id":id,"end":next.to_string()})).into_response())
}

pub(super) async fn cleanup(tx: &mut Tx) -> Result<()> {
    sqlx::query("DELETE FROM repositories r WHERE NOT EXISTS(SELECT 1 FROM session_repository s WHERE s.rid=r.rid)").execute(&mut **tx).await?;
    Ok(())
}

pub(super) async fn delete(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Reply {
    let (mut tx, uid) = member(&pool, &headers, true).await?;
    if sqlx::query("SELECT 1 FROM sessions WHERE sid=$1 AND uid<>$2")
        .bind(&id)
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    {
        return Err(Failure(
            StatusCode::FORBIDDEN,
            "NOT_OWNER",
            "Only the owner can withdraw a session",
        ));
    }
    let count=sqlx::query("WITH gone AS (DELETE FROM sessions WHERE uid=$1 AND sid=$2 RETURNING uid,provider,native_id) INSERT INTO tombstones SELECT * FROM gone ON CONFLICT DO NOTHING").bind(uid).bind(id).execute(&mut *tx).await?.rows_affected();
    if count > 0 {
        cleanup(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"status":"DELETED","removed":count>0})))
}

fn merge_failure(error: MergeError) -> Failure {
    match error {
        MergeError::Conflict => CONFLICT,
        MergeError::Gap | MergeError::Invalid => INVALID,
    }
}

#[test]
fn merge_errors_preserve_client_recovery_semantics() {
    for error in [MergeError::Gap, MergeError::Invalid] {
        assert_eq!(merge_failure(error).0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(merge_failure(MergeError::Conflict).0, StatusCode::CONFLICT);
}
