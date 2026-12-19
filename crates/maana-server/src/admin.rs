use super::*;
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};
use uuid::Uuid;

pub(super) fn probe(mut addr: SocketAddr) -> Result<()> {
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let timeout = Duration::from_secs(3);
    let mut conn = TcpStream::connect_timeout(&addr, timeout).map_err(|_| BUSY)?;
    conn.set_read_timeout(Some(timeout)).map_err(|_| BUSY)?;
    conn.write_all(b"GET /v1/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(|_| BUSY)?;
    let mut prefix = [0; 13];
    conn.read_exact(&mut prefix).map_err(|_| BUSY)?;
    if &prefix != b"HTTP/1.1 200 " {
        return Err(BUSY);
    }
    Ok(())
}

pub(super) async fn lock(tx: &mut Tx, uid: i64) -> Result<()> {
    sqlx::query("SELECT uid FROM accounts WHERE uid=$1 FOR UPDATE")
        .bind(uid)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(DENIED)?;
    Ok(())
}
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Invitation {
    invitation: String,
}

pub(super) async fn exchange(State(pool): State<PgPool>, Json(req): Json<Invitation>) -> Reply {
    let mut tx = pool.begin().await?;
    let key = digest(&req.invitation);
    let uid: i64 = sqlx::query_scalar("SELECT uid FROM invitations WHERE iid=$1")
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DENIED)?;
    lock(&mut tx, uid).await?;
    let consumed = sqlx::query(
        "DELETE FROM invitations WHERE iid=$1 AND uid=$2 AND expires_at>clock_timestamp()",
    )
    .bind(key)
    .bind(uid)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if consumed != 1 {
        return Err(DENIED);
    }
    let token = secret();
    let device: String =
        sqlx::query_scalar("INSERT INTO devices(uid,credential_ref) VALUES($1,$2) RETURNING did")
            .bind(uid)
            .bind(digest(&token))
            .fetch_one(&mut *tx)
            .await?;
    let handle: String = sqlx::query_scalar("SELECT handle FROM accounts WHERE uid=$1")
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"token":token,"device":device,"handle":handle})))
}
async fn invite(pool: &PgPool, handle: &str, ttl: i32) -> Result<()> {
    if !(1..=1440).contains(&ttl)
        || handle.is_empty()
        || handle.len() > 63
        || !handle.as_bytes()[0].is_ascii_alphanumeric()
        || !handle
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
    {
        return Err(INVALID);
    }
    let mut tx = pool.begin().await?;
    let created = sqlx::query("INSERT INTO accounts(handle) VALUES($1) ON CONFLICT DO NOTHING")
        .bind(handle)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let uid: i64 = sqlx::query_scalar("SELECT uid FROM accounts WHERE handle=$1 FOR UPDATE")
        .bind(handle)
        .fetch_one(&mut *tx)
        .await?;
    let key = secret();
    sqlx::query("INSERT INTO invitations VALUES($1,$2,clock_timestamp()+make_interval(mins=>$3))")
        .bind(digest(&key))
        .bind(uid)
        .bind(ttl)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let mode = if created == 1 {
        "Created account"
    } else {
        "Additional device for"
    };
    eprintln!("{mode} {handle}. One use, expires in {ttl} minutes.");
    println!("{key}");
    Ok(())
}
async fn purge(pool: &PgPool, handle: &str, yes: bool) -> Result<()> {
    let mut tx = pool.begin().await?;
    let Some(uid): Option<i64> =
        sqlx::query_scalar("SELECT uid FROM accounts WHERE handle=$1 FOR UPDATE")
            .bind(handle)
            .fetch_optional(&mut *tx)
            .await?
    else {
        println!("Account absent");
        return Ok(());
    };
    let (sessions,bytes,devices,invites):(i64,i64,i64,i64)=sqlx::query_as("SELECT count(*),coalesce(sum(size),0)::bigint,(SELECT count(*) FROM devices WHERE uid=$1),(SELECT count(*) FROM invitations WHERE uid=$1) FROM catalog WHERE uid=$1").bind(uid).fetch_one(&mut *tx).await?;
    if yes {
        sqlx::query("DELETE FROM accounts WHERE uid=$1")
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        ingest::cleanup(&mut tx).await?;
        tx.commit().await?;
    }
    let label = if yes { "Deleted" } else { "Dry run" };
    println!(
        "{label}: {sessions} sessions, {bytes} bytes, {devices} devices, {invites} invitations"
    );
    Ok(())
}
pub(super) async fn command(pool: &PgPool, args: &[String]) -> Result<()> {
    let parts = args.iter().map(String::as_str).collect::<Vec<_>>();
    match parts.as_slice() {
        ["user", "invite", "--handle", handle] => invite(pool, handle, 15).await,
        ["user", "invite", "--handle", handle, "--ttl", ttl] => {
            invite(pool, handle, ttl.parse().map_err(|_| INVALID)?).await
        }
        ["user", "delete", handle, flag @ ("--yes" | "--dry-run")] => {
            purge(pool, handle, *flag == "--yes").await
        }
        ["device", "revoke", id] => {
            let mut tx = pool.begin().await?;
            if let Some(uid) = sqlx::query_scalar("SELECT uid FROM devices WHERE did=$1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
            {
                lock(&mut tx, uid).await?;
                sqlx::query("DELETE FROM devices WHERE did=$1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            println!("Device inactive");
            Ok(())
        }
        _ => Err(INVALID),
    }
}
