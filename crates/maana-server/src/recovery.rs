use super::*;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    process::Command,
};

const CLOSED: Failure = Failure(
    StatusCode::SERVICE_UNAVAILABLE,
    "RECOVERY_REQUIRED",
    "Supply a current withdrawal export before opening this restored database",
);

pub(super) async fn open(pool: &PgPool) -> Result<()> {
    if sqlx::query("SELECT singleton FROM admission")
        .fetch_optional(pool)
        .await?
        .is_none()
    {
        return Err(CLOSED);
    }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Withdrawals {
    lineage: String,
    // Absent accounts were purged. Never infer identity from reusable handles.
    live: Vec<i64>,
    removed: Vec<(i64, String, String)>,
}
async fn export(pool: &PgPool, file: &str) -> Result<()> {
    open(pool).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let data = Withdrawals {
        lineage: sqlx::query_scalar("SELECT identifier FROM lineage")
            .fetch_one(&mut *tx)
            .await?,
        live: sqlx::query_scalar("SELECT uid FROM accounts")
            .fetch_all(&mut *tx)
            .await?,
        removed: sqlx::query_as("SELECT uid,provider,native_id FROM tombstones")
            .fetch_all(&mut *tx)
            .await?,
    };
    let mut output = OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(file)
        .map_err(|_| INVALID)?;
    output
        .write_all(&serde_json::to_vec(&data).map_err(|_| BUSY)?)
        .map_err(|_| BUSY)?;
    output.sync_all().map_err(|_| BUSY)?;
    Ok(())
}

async fn recover(pool: &PgPool, file: &str) -> Result<()> {
    let state: Withdrawals =
        serde_json::from_slice(&fs::read(file).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
    let mut tx = pool.begin().await?;
    sqlx::query("LOCK TABLE admission IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    if sqlx::query("SELECT singleton FROM admission")
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    {
        return Err(INVALID);
    }
    let lineage: String = sqlx::query_scalar("SELECT identifier FROM lineage")
        .fetch_one(&mut *tx)
        .await?;
    if state.lineage != lineage {
        return Err(CLOSED);
    }
    // Never revive old credentials, including invitations consumed since the dump.
    for stmt in ["DELETE FROM devices", "DELETE FROM invitations"] {
        sqlx::query(stmt).execute(&mut *tx).await?;
    }
    sqlx::query("DELETE FROM accounts WHERE NOT(uid=ANY($1))")
        .bind(&state.live)
        .execute(&mut *tx)
        .await?;
    for (uid, source, native) in state.removed {
        sqlx::query("DELETE FROM sessions WHERE uid=$1 AND provider=$2 AND native_id=$3")
            .bind(uid)
            .bind(&source)
            .bind(&native)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO tombstones SELECT uid,$2,$3 FROM accounts WHERE uid=$1 ON CONFLICT DO NOTHING").bind(uid).bind(&source).bind(&native).execute(&mut *tx).await?;
    }
    ingest::cleanup(&mut tx).await?;
    // Fork the lineage so the former primary cannot authorize a future replay.
    sqlx::query("UPDATE lineage SET identifier=gen_random_uuid()::text")
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO admission VALUES(true)")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn pg(program: &str, endpoint: &str) -> Result<Command> {
    let url = url::Url::parse(endpoint).map_err(|_| INVALID)?;
    let mut cmd = Command::new(program);
    let decode = |s: &str| {
        percent_encoding::percent_decode_str(s)
            .decode_utf8()
            .map(|s| s.into_owned())
            .map_err(|_| INVALID)
    };
    let db = decode(url.path().trim_start_matches('/'))?;
    if db.is_empty() || db.contains('=') || db.contains('/') {
        return Err(INVALID);
    }
    cmd.arg("--no-password")
        .arg("--dbname")
        .arg(db)
        .env_remove("DATABASE_URL");
    if let Some(host) = url.host_str() {
        cmd.env("PGHOST", host);
    }
    if let Some(port) = url.port() {
        cmd.env("PGPORT", port.to_string());
    }
    if !url.username().is_empty() {
        cmd.env("PGUSER", decode(url.username())?);
    }
    if let Some(password) = url.password() {
        cmd.env("PGPASSWORD", decode(password)?);
    }
    for (k, v) in url.query_pairs() {
        let field = match k.as_ref() {
            "host" => "PGHOST",
            "port" => "PGPORT",
            "sslmode" => "PGSSLMODE",
            _ => return Err(INVALID),
        };
        cmd.env(field, v.as_ref());
    }
    Ok(cmd)
}
pub(super) async fn command(pool: &PgPool, args: &[String], url: &str) -> Result<()> {
    let parts = args.iter().map(String::as_str).collect::<Vec<_>>();
    let status = match parts.as_slice() {
        ["withdrawals", file] => return export(pool, file).await,
        ["recover", file, "--yes"] => return recover(pool, file).await,
        ["backup", dir] => {
            open(pool).await?;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|_| INVALID)?;
            let path = Path::new(dir);
            let tmp = path.join("partial");
            let result = pg("pg_dump", url)?
                .args([
                    "--format=custom",
                    "--exclude-table-data=public.admission",
                    "--file",
                ])
                .arg(&tmp)
                .status()
                .map_err(|_| BUSY)?;
            if result.success() {
                fs::rename(tmp, path.join("snapshot")).map_err(|_| BUSY)?;
            }
            result
        }
        ["restore", dir, "--yes"] => {
            if sqlx::query("SELECT tablename FROM pg_tables WHERE schemaname='public'")
                .fetch_optional(pool)
                .await?
                .is_some()
            {
                return Err(INVALID);
            }
            let path = fs::canonicalize(Path::new(dir).join("snapshot")).map_err(|_| INVALID)?;
            pg("pg_restore", url)?
                .args([
                    "--single-transaction",
                    "--exit-on-error",
                    "--no-owner",
                    "--no-privileges",
                ])
                .arg(path)
                .status()
                .map_err(|_| BUSY)?
        }
        _ => return Err(INVALID),
    };
    if !status.success() {
        return Err(BUSY);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_passes_connection_options_outside_argv() -> Result<()> {
        let uri = "postgresql://sam:p%40ss@localhost:5433/team?sslmode=require";
        let cmd = pg("pg_dump", uri)?;
        let vars = cmd.get_envs().collect::<std::collections::BTreeMap<_, _>>();
        for (key, value) in [
            ("PGHOST", "localhost"),
            ("PGPORT", "5433"),
            ("PGUSER", "sam"),
            ("PGPASSWORD", "p@ss"),
            ("PGSSLMODE", "require"),
        ] {
            assert_eq!(
                vars[std::ffi::OsStr::new(key)],
                Some(std::ffi::OsStr::new(value))
            );
        }
        assert!(cmd.get_args().eq(["--no-password", "--dbname", "team"]));
        let socket = pg("pg_restore", "postgres:///team?host=/tmp&port=5434")?;
        assert!(
            socket
                .get_envs()
                .any(|(k, v)| k == "PGPORT" && v == Some("5434".as_ref()))
        );
        for uri in [
            "postgres://localhost/",
            "postgres:///a%3Db",
            "postgres:///a%2Fb",
            "postgres:///team?unknown=x",
        ] {
            assert!(pg("pg_dump", uri).is_err());
        }
        Ok(())
    }
}
