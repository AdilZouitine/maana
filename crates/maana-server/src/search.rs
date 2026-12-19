use super::*;

fn role(value: &Value) -> Option<&str> {
    ["/role", "/message/role", "/payload/role", "/type"]
        .iter()
        .filter_map(|path| value.pointer(path)?.as_str())
        .find(|s| matches!(*s, "user" | "assistant" | "system" | "tool" | "developer"))
}

// Index only newline-terminated records. The durable cursor and projections
// commit with the append. A partial record is recovered from the original chunks.
pub(super) async fn index(tx: &mut Tx, id: &str, offset: i64, suffix: &[u8]) -> Result<()> {
    let Some(last) = suffix.iter().rposition(|b| *b == b'\n') else {
        return Ok(());
    };
    let mut pos: i64 = sqlx::query_scalar("SELECT through_offset FROM indexed WHERE sid=$1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .unwrap_or(0);
    let mut bytes = ingest::range(tx, id, pos, offset).await?;
    bytes.extend_from_slice(&suffix[..=last]);
    let mut offsets = Vec::new();
    let mut lengths = Vec::new();
    let mut roles = Vec::new();
    let mut texts = Vec::new();
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let record: Value = serde_json::from_slice(line).unwrap_or_default();
        let kind = role(&record);
        let own_tool = ["/name", "/payload/name", "/tool_name"]
            .iter()
            .filter_map(|k| record.pointer(k)?.as_str())
            .any(|name| name.starts_with("maana_") || name.starts_with("mcp__maana__"));
        if !own_tool {
            for (i, piece) in line.chunks(8192).enumerate() {
                offsets.push(pos + (i * 8192) as i64);
                lengths.push(piece.len() as i32);
                roles.push(kind.map(str::to_owned));
                texts.push(String::from_utf8_lossy(piece).replace('\0', " "));
            }
        }
        pos += line.len() as i64;
    }
    sqlx::query("INSERT INTO fragments SELECT $1,off,len,kind,to_tsvector('simple',body) FROM unnest($2::bigint[],$3::integer[],$4::text[],$5::text[]) AS f(off,len,kind,body)").bind(id).bind(offsets).bind(lengths).bind(roles).bind(texts).execute(&mut **tx).await?;
    sqlx::query("INSERT INTO indexed VALUES($1,$2) ON CONFLICT(sid) DO UPDATE SET through_offset=excluded.through_offset").bind(id).bind(pos).execute(&mut **tx).await?;
    Ok(())
}

pub(super) async fn rebuild(pool: &PgPool) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("LOCK TABLE accounts IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM fragments")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM indexed").execute(&mut *tx).await?;
    let all: Vec<(String, i64)> = sqlx::query_as("SELECT sid,size FROM activity")
        .fetch_all(&mut *tx)
        .await?;
    for (sid, size) in &all {
        for start in (0..*size).step_by(maana_core::BLOCK_LIMIT) {
            let bytes = ingest::range(
                &mut tx,
                sid,
                start,
                (*size).min(start + maana_core::BLOCK_LIMIT as i64),
            )
            .await?;
            index(&mut tx, sid, start, &bytes).await?;
        }
    }
    tx.commit().await?;
    println!("Rebuilt {} sessions", all.len());
    Ok(())
}
