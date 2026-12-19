#![forbid(unsafe_code)]
mod admin;
mod ingest;
mod read;
mod recovery;
mod search;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction, postgres::PgPoolOptions};
use std::{env, net::SocketAddr, process::ExitCode};

type Tx = Transaction<'static, Postgres>;
type Result<T> = std::result::Result<T, Failure>;
type Reply = Result<Json<Value>>;

#[derive(Debug)]
struct Failure(StatusCode, &'static str, &'static str);

const INVALID: Failure = Failure(
    StatusCode::UNPROCESSABLE_ENTITY,
    "INVALID_ARGUMENT",
    "Check request fields",
);
const DENIED: Failure = Failure(
    StatusCode::UNAUTHORIZED,
    "UNAUTHORIZED",
    "Check invitation or device access",
);
const MISSING: Failure = Failure(StatusCode::NOT_FOUND, "NOT_FOUND", "Session unavailable");
const CONFLICT: Failure = Failure(StatusCode::CONFLICT, "CONFLICT", "Source has changed");
const BUSY: Failure = Failure(
    StatusCode::SERVICE_UNAVAILABLE,
    "UNAVAILABLE",
    "Retry later",
);

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        if let sqlx::Error::Database(e) = error {
            if e.code().is_some_and(|c| c.starts_with("22")) {
                return INVALID;
            }
            eprintln!(
                "Database operation failed ({})",
                e.code().as_deref().unwrap_or("unknown")
            );
        }
        BUSY
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"code":self.1,"message":self.2}))).into_response()
    }
}

fn digest(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

async fn member(pool: &PgPool, headers: &HeaderMap, write: bool) -> Result<(Tx, i64)> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|s| s.len() == 64)
        .ok_or(DENIED)?;
    let key = digest(token);
    let mut tx = pool.begin().await?;
    if !write {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
    }
    let uid: i64 = sqlx::query_scalar("SELECT uid FROM devices WHERE credential_ref=$1")
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DENIED)?;
    if write {
        // Serialize all mutations for the owner, including a first append without a session row.
        admin::lock(&mut tx, uid).await?;
        sqlx::query("SELECT did FROM devices WHERE credential_ref=$1 AND uid=$2 FOR UPDATE")
            .bind(key)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(DENIED)?;
    }
    Ok((tx, uid))
}

async fn me(State(pool): State<PgPool>, headers: HeaderMap) -> Reply {
    let (mut tx, uid) = member(&pool, &headers, false).await?;
    let token = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or(DENIED)?;
    let (handle,device):(String,String)=sqlx::query_as("SELECT handle,did FROM accounts JOIN devices USING(uid) WHERE credential_ref=$1 AND uid=$2").bind(digest(token)).bind(uid).fetch_one(&mut *tx).await?;
    Ok(Json(json!({"handle":handle,"device":device})))
}

async fn health(State(pool): State<PgPool>) -> Reply {
    sqlx::query("SELECT 1 FROM accounts LIMIT 1")
        .execute(&pool)
        .await?;
    Ok(Json(json!({"version":1,"ready":true})))
}
async fn sanitize_rejection(response: Response) -> Response {
    if response.status().is_client_error()
        && response
            .headers()
            .get("content-type")
            .is_none_or(|h| h != "application/json")
    {
        return (
            response.status(),
            Json(
                json!({"code":"INVALID_ARGUMENT","message":"Check route, payload size and fields"}),
            ),
        )
            .into_response();
    }
    response
}
fn api(pool: PgPool) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/me", get(me))
        .route("/v1/devices", post(admin::exchange))
        .route("/v1/sync/inspect", post(ingest::inspect))
        .route("/v1/sync/append", post(ingest::append))
        .route("/v1/sessions/{id}", delete(ingest::delete))
        .route("/v1/sessions/list", post(read::list))
        .route("/v1/sessions/read", post(read::read))
        .route("/v1/search", post(read::search))
        .route("/v1/grep", post(read::grep))
        .layer(DefaultBodyLimit::max(1048576 + 8196))
        .layer(axum::middleware::map_response(sanitize_rejection))
        .with_state(pool)
}

async fn shutdown() {
    let term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
    wait_for_shutdown(term, tokio::signal::ctrl_c()).await;
}

async fn wait_for_shutdown(
    term: std::io::Result<tokio::signal::unix::Signal>,
    interrupt: impl Future<Output = std::io::Result<()>>,
) {
    if let Ok(mut term) = term {
        tokio::select! { _=term.recv()=>{},_=interrupt=>{} }
    } else {
        let _ = interrupt.await;
    }
}

#[tokio::test]
async fn interrupt_still_works_when_term_registration_fails() {
    let mut received = false;
    wait_for_shutdown(Err(std::io::Error::other("signal unavailable")), async {
        received = true;
        Ok(())
    })
    .await;
    assert!(received);
}

async fn run() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let cmd = args.first().map_or("serve", String::as_str);
    if matches!(cmd, "--help" | "-h" | "help") {
        println!(
            "maana-server [serve|healthcheck|migrate|reindex]\nmaana-server user invite --handle sam [--ttl MINUTES]\nmaana-server user delete HANDLE --dry-run|--yes\nmaana-server device revoke ID\nmaana-server backup DIR | withdrawals FILE | restore DIR --yes | recover FILE --yes\nSet DATABASE_URL and optionally MAANA_BIND (127.0.0.1:8080)."
        );
        return Ok(());
    }
    if cmd == "--version" {
        println!("maana-server {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let addr: SocketAddr = env::var("MAANA_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .map_err(|_| INVALID)?;
    if cmd == "healthcheck" {
        return admin::probe(addr);
    }
    let url = env::var("DATABASE_URL")
        .map_err(|_| Failure(StatusCode::BAD_REQUEST, "DATABASE_URL", "Set DATABASE_URL"))?;
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect(&url)
        .await?;
    if matches!(cmd, "serve" | "migrate") {
        sqlx::migrate!().run(&pool).await.map_err(|_| {
            Failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "MIGRATION",
                "Check database schema and permissions",
            )
        })?;
    }
    if matches!(cmd, "restore" | "recover" | "backup" | "withdrawals") {
        return recovery::command(&pool, &args, &url).await;
    }
    recovery::open(&pool).await?;
    match cmd {
        "serve" => {
            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .map_err(|_| BUSY)?;
            eprintln!(
                "Maana listening on {}",
                listener.local_addr().map_err(|_| BUSY)?
            );
            axum::serve(listener, api(pool))
                .with_graceful_shutdown(shutdown())
                .await
                .map_err(|_| BUSY)
        }
        "migrate" => Ok(()),
        "reindex" => search::rebuild(&pool).await,
        _ => admin::command(&pool, &args).await,
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(status, code, message)) => {
            eprintln!("{code}: {message}");
            ExitCode::from(if status.is_client_error() { 2 } else { 4 })
        }
    }
}

#[test]
fn exhausted_database_pool_returns_a_generic_retry() {
    let response = Failure::from(sqlx::Error::PoolTimedOut);
    assert_eq!(response.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.1, "UNAVAILABLE");
    assert_eq!(response.2, "Retry later");
}
