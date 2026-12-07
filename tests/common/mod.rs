// Shared helpers for API tests. Each test file does `mod common;`,
// so helpers one file doesn't use would otherwise warn.
#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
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

/// A fresh app backed by its own temporary SQLite file, with migrations run.
pub async fn test_app_with(config: labstash::Config) -> Router {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "labstash-test-{}-{}.db",
        std::process::id(),
        n
    ));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let pool = labstash::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("connect to test database");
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
    body["key"].as_str().expect("setup returns a key").to_string()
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
        body["key"].as_str().expect("login returns a key").to_string(),
    )
}

/// Creates a key for the caller and returns the full response (including "key").
pub async fn create_key(app: &Router, key: &str, body: Value) -> (StatusCode, Value) {
    send(app, "POST", "/v1/keys", Some(key), Some(body)).await
}
