//! v1.0: every error answers `{"error": "..."}`, including axum's own rejections
//! (unparseable body, bad path or query) and unknown routes, so any frontend
//! handles one format.

mod common;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use common::{owner_app, send};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Sends a raw body with an optional content type. Returns the status and the body as JSON.
async fn raw(
    app: &Router,
    method: &str,
    uri: &str,
    key: &str,
    content_type: Option<&str>,
    body: &str,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {key}"));
    if let Some(ct) = content_type {
        builder = builder.header("content-type", ct);
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        panic!(
            "{method} {uri} answered {status} with a body that isn't JSON: {:?}",
            String::from_utf8_lossy(&bytes)
        )
    });
    (status, body)
}

fn message(body: &Value) -> &str {
    body["error"]
        .as_str()
        .unwrap_or_else(|| panic!("no \"error\" in {body}"))
}

#[tokio::test]
async fn broken_json_is_400_with_an_error_body() {
    let (app, key) = owner_app().await;
    let (status, body) = raw(
        &app,
        "POST",
        "/v1/locations",
        &key,
        Some("application/json"),
        "{nope",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!message(&body).is_empty());
}

#[tokio::test]
async fn missing_content_type_is_415_with_an_error_body() {
    let (app, key) = owner_app().await;
    let (status, body) = raw(&app, "POST", "/v1/locations", &key, None, "{}").await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(message(&body).contains("application/json"), "{body}");
}

#[tokio::test]
async fn wrong_field_type_is_422_naming_the_field() {
    let (app, key) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(&key),
        Some(json!({"code": "P1", "kind": "storage", "name": 5})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(message(&body).contains("name"), "{body}");
}

#[tokio::test]
async fn missing_field_is_422_naming_the_field() {
    let (app, key) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(&key),
        Some(json!({"kind": "storage", "name": "Shelf 1"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(message(&body).contains("code"), "{body}");
}

#[tokio::test]
async fn bad_path_id_is_400_with_an_error_body() {
    let (app, key) = owner_app().await;
    let (status, body) = send(&app, "GET", "/v1/items/abc", Some(&key), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!message(&body).is_empty());
}

#[tokio::test]
async fn bad_query_is_400_with_an_error_body() {
    let (app, key) = owner_app().await;
    let (status, body) = send(&app, "GET", "/v1/operations?limit=many", Some(&key), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message(&body).contains("limit"), "{body}");
}

#[tokio::test]
async fn unknown_route_is_404_with_an_error_body() {
    let (app, key) = owner_app().await;
    let (status, body) = send(&app, "GET", "/v1/nothing-here", Some(&key), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(message(&body), "not found");
}

#[tokio::test]
async fn wrong_method_is_405_with_an_error_body() {
    let (app, key) = owner_app().await;
    let (status, body) = send(&app, "PUT", "/v1/items", Some(&key), Some(json!({}))).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(!message(&body).is_empty());
}
