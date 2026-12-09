//! M7: the browser UI on WEB_ORIGIN may call the REST API. /mcp gets no CORS headers.

mod common;

use axum::{
    Router,
    http::{HeaderMap, StatusCode},
};
use common::{BOOTSTRAP, send_with_headers, setup_owner, test_app_with};

const UI: &str = "https://ui.example.com";
const DEV_UI: &str = "http://localhost:5173";

async fn app_with_origins(origins: &[&str]) -> Router {
    test_app_with(labstash::Config {
        bootstrap_token: Some(BOOTSTRAP.to_string()),
        web_origins: origins.iter().map(|o| o.to_string()).collect(),
        ..Default::default()
    })
    .await
}

fn allow_origin(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("access-control-allow-origin")
        .map(|v| v.to_str().unwrap())
}

/// A comma-separated header as lowercase entries.
fn list(headers: &HeaderMap, name: &str) -> Vec<String> {
    headers
        .get(name)
        .map(|v| v.to_str().unwrap())
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

async fn preflight(app: &Router, uri: &str, origin: &str, method: &str) -> (StatusCode, HeaderMap) {
    let (status, headers, _) = send_with_headers(
        app,
        "OPTIONS",
        uri,
        None,
        &[
            ("origin", origin),
            ("access-control-request-method", method),
            (
                "access-control-request-headers",
                "authorization,content-type",
            ),
        ],
        None,
    )
    .await;
    (status, headers)
}

#[tokio::test]
async fn preflight_from_web_origin_is_allowed() {
    let app = app_with_origins(&[UI]).await;
    let (status, headers) = preflight(&app, "/v1/items/1", UI, "PATCH").await;

    assert!(status.is_success(), "preflight answered {status}");
    assert_eq!(allow_origin(&headers), Some(UI));
    let methods = list(&headers, "access-control-allow-methods");
    for method in ["get", "post", "patch", "delete"] {
        assert!(
            methods.contains(&method.to_string()),
            "{method} missing: {methods:?}"
        );
    }
    let allowed = list(&headers, "access-control-allow-headers");
    for header in ["authorization", "content-type"] {
        assert!(
            allowed.contains(&header.to_string()),
            "{header} missing: {allowed:?}"
        );
    }
}

#[tokio::test]
async fn login_preflight_is_allowed() {
    let app = app_with_origins(&[UI]).await;
    let (status, headers) = preflight(&app, "/v1/login", UI, "POST").await;
    assert!(status.is_success(), "preflight answered {status}");
    assert_eq!(allow_origin(&headers), Some(UI));
}

#[tokio::test]
async fn request_from_web_origin_gets_allow_origin() {
    let app = app_with_origins(&[UI]).await;
    let owner = setup_owner(&app).await;
    let (status, headers, _) = send_with_headers(
        &app,
        "GET",
        "/v1/items",
        Some(&owner),
        &[("origin", UI)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(allow_origin(&headers), Some(UI));
    // Origins differ in their responses, so caches must keep them apart.
    assert!(list(&headers, "vary").contains(&"origin".to_string()));
}

#[tokio::test]
async fn error_responses_carry_cors_headers_so_the_ui_can_read_them() {
    let app = app_with_origins(&[UI]).await;
    let (status, headers, body) =
        send_with_headers(&app, "GET", "/v1/items", None, &[("origin", UI)], None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(allow_origin(&headers), Some(UI));
    assert_eq!(body["error"], "unauthorized");
}

#[tokio::test]
async fn every_listed_origin_is_allowed() {
    let app = app_with_origins(&[UI, DEV_UI]).await;
    let (_, headers) = preflight(&app, "/v1/items", DEV_UI, "GET").await;
    assert_eq!(allow_origin(&headers), Some(DEV_UI));
}

#[tokio::test]
async fn other_origins_get_no_cors_headers() {
    let app = app_with_origins(&[UI]).await;
    let (_, headers) = preflight(&app, "/v1/items", "https://evil.example.com", "GET").await;
    assert_eq!(allow_origin(&headers), None);

    let (_, headers, _) = send_with_headers(
        &app,
        "GET",
        "/v1/items",
        None,
        &[("origin", "https://evil.example.com")],
        None,
    )
    .await;
    assert_eq!(allow_origin(&headers), None);
}

#[tokio::test]
async fn no_cors_headers_when_web_origin_is_unset() {
    let app = app_with_origins(&[]).await;
    let (_, headers) = preflight(&app, "/v1/items", UI, "GET").await;
    assert_eq!(allow_origin(&headers), None);
}

#[tokio::test]
async fn mcp_gets_no_cors_headers() {
    let app = app_with_origins(&[UI]).await;
    let (_, headers) = preflight(&app, "/mcp", UI, "POST").await;
    assert_eq!(allow_origin(&headers), None);

    let (_, headers, _) = send_with_headers(
        &app,
        "POST",
        "/mcp",
        None,
        &[
            ("origin", UI),
            ("accept", "application/json, text/event-stream"),
        ],
        Some(serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    )
    .await;
    assert_eq!(allow_origin(&headers), None);
}

#[tokio::test]
async fn credentials_are_not_allowed() {
    // The UI sends a Bearer key, never cookies.
    let app = app_with_origins(&[UI]).await;
    let (_, headers) = preflight(&app, "/v1/items", UI, "GET").await;
    assert!(headers.get("access-control-allow-credentials").is_none());
}
