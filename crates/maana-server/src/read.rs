use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Read {
    id: String,
    start: Option<String>,
    length: Option<u32>,
    revision: Option<String>,
    cursor: Option<String>,
    format: Option<String>,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Filters {
    author: Option<String>,
    repo: Option<String>,
    source: Option<String>,
    from: Option<String>,
    to: Option<String>,
    cursor: Option<String>,
    limit: Option<u8>,
    query: Option<String>,
    regex: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Session {
    sid: String,
    author: String,
    repo: String,
    source: String,
    size: i64,
    observed: String,
}
impl Session {
    fn metadata(&self) -> Value {
        json!({"id":self.sid,"author":self.author,"repo":self.repo,"source":self.source,"size":self.size.to_string(),"revision":self.size.to_string(),"date":self.observed,"date_origin":"observed"})
    }
}
const SELECT: &str = r#"SELECT sid,author,repo,source,size,to_char(observed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS observed FROM catalog"#;
const CURSOR: Failure = Failure(StatusCode::CONFLICT, "INVALID_CURSOR", "Restart pagination");
fn encode<T: Serialize>(v: T) -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v).map_err(|_| INVALID)?))
}
fn decode<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    if s.len() > 8192 {
        return Err(CURSOR);
    }
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(s).map_err(|_| CURSOR)?).map_err(|_| CURSOR)
}
fn number(s: &str) -> Result<i64> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID);
    }
    s.parse().map_err(|_| INVALID)
}

pub(super) async fn read(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Json(q): Json<Read>,
) -> Reply {
    let (mut tx, _) = member(&pool, &headers, false).await?;
    let session: Session = sqlx::query_as(&format!("{SELECT} WHERE sid=$1"))
        .bind(&q.id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(MISSING)?;
    let (start, bound, length, compact) = if let Some(cursor) = q.cursor {
        let (id, start, bound, length, compact): (String, i64, i64, u32, bool) = decode(&cursor)?;
        if id != q.id
            || q.start.is_some()
            || q.length.is_some()
            || q.revision.is_some()
            || q.format.is_some()
        {
            return Err(CURSOR);
        }
        (start, bound, length, compact)
    } else {
        let compact = match q.format.as_deref() {
            None | Some("raw") => false,
            Some("compact") => true,
            _ => return Err(INVALID),
        };
        (
            number(q.start.as_deref().unwrap_or("0"))?,
            q.revision
                .as_deref()
                .map(number)
                .transpose()?
                .unwrap_or(session.size),
            q.length.unwrap_or(32768),
            compact,
        )
    };
    if start < 0 || start > bound || bound > session.size || !(1..=131072).contains(&length) {
        return Err(Failure(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "INVALID_RANGE",
            "Use 0 <= start <= revision <= size and length 1..131072",
        ));
    }
    let end = bound.min(start.saturating_add(i64::from(length)));
    let mut bytes = ingest::range(&mut tx, &q.id, start, end).await?;
    if compact {
        let mut view = Vec::new();
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            let record: Value = serde_json::from_slice(line).unwrap_or_default();
            if let Some(text) = ["/message/content", "/payload/message", "/content", "/text"]
                .iter()
                .find_map(|p| record.pointer(p)?.as_str())
            {
                view.extend_from_slice(text.as_bytes());
                view.push(b'\n');
            } else {
                view.extend_from_slice(line)
            }
        }
        bytes = view;
    }
    let mut data = session.metadata();
    data["revision"] = json!(bound.to_string());
    data["start"] = json!(start.to_string());
    data["end"] = json!(end.to_string());
    data["encoding"] = json!("base64");
    data["format"] = json!(if compact { "compact" } else { "raw" });
    data["content"] = json!(STANDARD.encode(bytes));
    data["complete"] = json!(end == bound);
    data["next_cursor"] = if end < bound {
        json!(encode((&q.id, end, bound, length, compact))?)
    } else {
        Value::Null
    };
    Ok(Json(data))
}

#[derive(Clone, Copy, PartialEq, Serialize)]
enum Mode {
    List,
    Search,
    Grep,
}

pub(super) async fn list(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Json(q): Json<Filters>,
) -> Reply {
    pages(&pool, &headers, q, Mode::List).await
}
pub(super) async fn search(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Json(q): Json<Filters>,
) -> Reply {
    pages(&pool, &headers, q, Mode::Search).await
}
pub(super) async fn grep(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Json(q): Json<Filters>,
) -> Reply {
    pages(&pool, &headers, q, Mode::Grep).await
}

async fn sessions(tx: &mut Tx, q: &Filters) -> Result<Vec<Session>> {
    if let Some(handle) = &q.author
        && sqlx::query("SELECT 1 FROM accounts WHERE handle=$1")
            .bind(handle)
            .fetch_optional(&mut **tx)
            .await?
            .is_none()
    {
        return Err(Failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "UNKNOWN_AUTHOR",
            "Check visible authors using sessions",
        ));
    }
    let sql = format!(
        "{SELECT} WHERE ($1::text IS NULL OR author=$1) AND ($2::text IS NULL OR repo=$2) AND ($3::text IS NULL OR source=$3) AND ($4::text IS NULL OR observed_at >= $4::text::timestamptz) AND ($5::text IS NULL OR observed_at < $5::text::timestamptz) ORDER BY observed_at DESC,sid"
    );
    Ok(sqlx::query_as(&sql)
        .bind(&q.author)
        .bind(&q.repo)
        .bind(&q.source)
        .bind(&q.from)
        .bind(&q.to)
        .fetch_all(&mut **tx)
        .await?)
}

async fn snippet(
    tx: &mut Tx,
    s: &Session,
    start: i64,
    end: i64,
    role: Option<String>,
) -> Result<Value> {
    let lo = (start - 100).max(0);
    let hi = (end + 100).min(s.size).min(start + 8192);
    let bytes = ingest::range(tx, &s.sid, lo, hi).await?;
    let mut row = s.metadata();
    row["start"] = json!(start.to_string());
    row["end"] = json!(end.to_string());
    row["excerpt"] = json!(String::from_utf8_lossy(&bytes));
    row["excerpt_start"] = json!(lo.to_string());
    row["excerpt_end"] = json!(hi.to_string());
    row["role"] = json!(role.unwrap_or_else(|| "unknown".into()));
    Ok(row)
}

async fn ranked(
    tx: &mut Tx,
    rows: &[Session],
    term: &str,
    skip: usize,
    n: usize,
) -> Result<Vec<Value>> {
    let by_id = rows
        .iter()
        .map(|s| (s.sid.as_str(), s))
        .collect::<std::collections::BTreeMap<_, _>>();
    let hits:Vec<(String,i64,i32,Option<String>)>=sqlx::query_as(
 "WITH best AS (SELECT DISTINCT ON (sid) sid,byte_offset,length,role,ts_rank_cd(terms,q) AS score
 FROM fragments,plainto_tsquery('simple',$1) q WHERE terms @@ q AND sid=ANY($2)
 ORDER BY sid,score DESC,byte_offset) SELECT sid,byte_offset,length,role FROM best ORDER BY score DESC,sid LIMIT $3 OFFSET $4")
 .bind(term).bind(by_id.keys().copied().collect::<Vec<_>>()).bind(n as i64).bind(skip as i64).fetch_all(&mut **tx).await?;
    let mut items = Vec::new();
    for (id, pos, len, role) in hits {
        let s = by_id.get(id.as_str()).ok_or(BUSY)?;
        items.push(snippet(tx, s, pos, pos + i64::from(len), role).await?);
    }
    Ok(items)
}

async fn matches(
    tx: &mut Tx,
    rows: &[Session],
    term: &str,
    regex: bool,
    mut skip: usize,
    n: usize,
) -> Result<Vec<Value>> {
    let pat = if regex {
        term.to_owned()
    } else {
        regex::escape(term)
    };
    let re = regex::bytes::RegexBuilder::new(&pat)
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map_err(|_| INVALID)?;
    if re.is_match(b"") {
        return Err(INVALID);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut items = Vec::new();
    for s in rows {
        if s.size > 128 * 1024 * 1024 {
            return Err(Failure(
                StatusCode::UNPROCESSABLE_ENTITY,
                "SCAN_LIMIT",
                "Narrow filters or use raw read",
            ));
        }
        let bytes = ingest::range(tx, &s.sid, 0, s.size).await?;
        let mut pos = 0;
        while pos <= bytes.len() {
            check_deadline(Instant::now(), deadline)?;
            let Some(m) = re.find_at(&bytes, pos) else {
                break;
            };
            if m.is_empty() {
                return Err(INVALID);
            }
            pos = if regex { m.end() } else { m.start() + 1 };
            if skip != 0 {
                skip -= 1;
                continue;
            }
            let start = m.start() as i64;
            let role:Option<String>=sqlx::query_scalar("SELECT role FROM fragments WHERE sid=$1 AND byte_offset<=$2 AND byte_offset+length>$2 ORDER BY byte_offset DESC LIMIT 1").bind(&s.sid).bind(start).fetch_optional(&mut **tx).await?.flatten();
            items.push(snippet(tx, s, start, m.end() as i64, role).await?);
            if items.len() == n {
                return Ok(items);
            }
        }
    }
    Ok(items)
}

async fn pages(pool: &PgPool, headers: &HeaderMap, mut q: Filters, mode: Mode) -> Reply {
    let (mut tx, _) = member(pool, headers, false).await?;
    let limit = usize::from(q.limit.unwrap_or(10));
    let cursor = q.cursor.take();
    let term = q.query.as_deref().unwrap_or_default();
    if !(1..=50).contains(&limit)
        || term.len() > 4096
        || (mode != Mode::List && term.is_empty())
        || (mode == Mode::List && q.query.is_some())
        || (mode != Mode::Grep && q.regex.is_some())
    {
        return Err(INVALID);
    }
    let rows = sessions(&mut tx, &q).await?;
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(mode, &q)).map_err(|_| INVALID)?);
    for s in &rows {
        hash.update(&s.sid);
        hash.update(s.size.to_be_bytes())
    }
    let snapshot = format!("{:x}", hash.finalize());
    let skip = if let Some(c) = cursor {
        let (stamp, skip): (String, usize) = decode(&c)?;
        if stamp != snapshot || skip > i64::MAX as usize {
            return Err(CURSOR);
        }
        skip
    } else {
        0
    };
    let mut items = match mode {
        Mode::List => rows
            .iter()
            .skip(skip)
            .take(limit + 1)
            .map(Session::metadata)
            .collect(),
        Mode::Search => ranked(&mut tx, &rows, term, skip, limit + 1).await?,
        Mode::Grep => {
            matches(
                &mut tx,
                &rows,
                term,
                q.regex.unwrap_or(false),
                skip,
                limit + 1,
            )
            .await?
        }
    };
    let complete = items.len() <= limit;
    items.truncate(limit);
    let next = if complete {
        None
    } else {
        Some(encode((snapshot, skip + limit))?)
    };
    Ok(Json(
        json!({"items":items,"next_cursor":next,"complete":complete,"index_pending":false}),
    ))
}

fn check_deadline(now: Instant, deadline: Instant) -> Result<()> {
    if now > deadline {
        return Err(Failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "SCAN_TIMEOUT",
            "Narrow filters",
        ));
    }
    Ok(())
}

#[test]
fn scans_expire_only_after_the_deadline() {
    let deadline = Instant::now();
    assert!(check_deadline(deadline, deadline).is_ok());
    assert!(matches!(
        check_deadline(deadline + Duration::from_nanos(1), deadline),
        Err(Failure(StatusCode::SERVICE_UNAVAILABLE, "SCAN_TIMEOUT", _))
    ));
}
