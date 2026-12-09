// Shared helpers for API tests. Each test file does `mod common;`,
// so helpers one file doesn't use would otherwise warn.
#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use tower::ServiceExt;

pub const BOOTSTRAP: &str = "test-bootstrap-token";
pub const OWNER_EMAIL: &str = "first-owner@example.com";
pub const OWNER_PASSWORD: &str = "owner-password";

/// A fresh app with BOOTSTRAP_TOKEN set and no users yet.
pub async fn test_app() -> Router {
    test_app_with(labstash::Config {
        bootstrap_token: Some(BOOTSTRAP.to_string()),
        ..Default::default()
    })
    .await
}

/// The Postgres server tests use. Each test gets its own schema in it.
pub fn database_url() -> String {
    std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:55432/postgres".to_string())
}

/// A fresh app in its own Postgres schema, with migrations run.
pub async fn test_app_with(config: labstash::Config) -> Router {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    static CLEANED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    let pid = std::process::id();
    let schema = format!(
        "labstash_test_{pid}_{}",
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let base = database_url();

    let mut admin = PgConnection::connect(&base)
        .await
        .unwrap_or_else(|e| panic!("can't reach the test database at {base}: {e}"));
    // Once per test binary: drop schemas left by earlier runs. Test binaries
    // run one after another, so none of these belong to a running test.
    CLEANED
        .get_or_init(|| async {
            let old: Vec<String> = sqlx::query_scalar(
                "SELECT nspname::text FROM pg_namespace WHERE nspname LIKE 'labstash\\_test\\_%' AND nspname NOT LIKE $1",
            )
            .bind(format!("labstash\\_test\\_{pid}\\_%"))
            .fetch_all(&mut admin)
            .await
            .expect("list old test schemas");
            for name in old {
                sqlx::raw_sql(AssertSqlSafe(format!("DROP SCHEMA \"{name}\" CASCADE")))
                    .execute(&mut admin)
                    .await
                    .expect("drop old test schema");
            }
        })
        .await;
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
        .execute(&mut admin)
        .await
        .expect("create test schema");
    admin.close().await.ok();

    let separator = if base.contains('?') { '&' } else { '?' };
    let pool = labstash::connect(&format!("{base}{separator}options[search_path]={schema}"))
        .await
        .expect("connect to test schema");
    labstash::app(pool, config)
}

/// A fresh app that has been set up. Returns the app and the owner's key.
pub async fn owner_app() -> (Router, String) {
    let app = test_app().await;
    let key = setup_owner(&app).await;
    (app, key)
}

/// Sends one request, with `Authorization: Bearer <key>` when a key is given.
/// Returns the status and body. A body that isn't JSON comes back as a JSON
/// string; an empty body as null.
pub async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(key) = key {
        builder = builder.header("authorization", format!("Bearer {key}"));
    }
    let request = match body {
        Some(json) => builder
            .header("content-type", "application/json")
            .body(Body::from(json.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, body)
}

/// Like `send`, but with extra request headers, and the response headers come back too.
pub async fn send_with_headers(
    app: &Router,
    method: &str,
    uri: &str,
    key: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(key) = key {
        builder = builder.header("authorization", format!("Bearer {key}"));
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = match body {
        Some(json) => builder
            .header("content-type", "application/json")
            .body(Body::from(json.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, headers, body)
}

/// Runs POST /v1/setup and returns the owner's key.
pub async fn setup_owner(app: &Router) -> String {
    let (status, body) = send(
        app,
        "POST",
        "/v1/setup",
        None,
        Some(json!({
            "token": BOOTSTRAP,
            "name": "Owner",
            "email": OWNER_EMAIL,
            "password": OWNER_PASSWORD,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "setup failed: {body}");
    body["key"]
        .as_str()
        .expect("setup returns a key")
        .to_string()
}

/// The owner creates a user with `role` and that user logs in.
/// Returns the user's id and their login key.
pub async fn user_with_role(app: &Router, owner_key: &str, role: &str) -> (Value, String) {
    let email = format!("{role}@example.com");
    let password = format!("{role}-password");
    let (status, user) = send(
        app,
        "POST",
        "/v1/users",
        Some(owner_key),
        Some(json!({"kind": "user", "name": role, "email": email, "role": role, "password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create user failed: {user}");

    let (status, body) = send(
        app,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": email, "password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login failed: {body}");
    (
        user["id"].clone(),
        body["key"]
            .as_str()
            .expect("login returns a key")
            .to_string(),
    )
}

/// Creates a key for the caller and returns the full response (including "key").
pub async fn create_key(app: &Router, key: &str, body: Value) -> (StatusCode, Value) {
    send(app, "POST", "/v1/keys", Some(key), Some(body)).await
}
