//! M2: setup, login, and the 401/403 rules.
//! Done when: 401 revoked key, 401 disabled user, 403 viewer writing.

mod common;

use axum::http::StatusCode;
use common::{
    BOOTSTRAP, OWNER_EMAIL, OWNER_PASSWORD, create_key, owner_app, send, setup_owner, test_app,
    test_app_with, user_with_role,
};
use serde_json::{Value, json};

fn setup_body(token: &str) -> Value {
    json!({"token": token, "name": "Owner", "email": OWNER_EMAIL, "password": OWNER_PASSWORD})
}

// ---- setup ----

#[tokio::test]
async fn setup_creates_owner_and_returns_working_key() {
    let app = test_app().await;
    let (status, body) = send(&app, "POST", "/v1/setup", None, Some(setup_body(BOOTSTRAP))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let key = body["key"].as_str().expect("key in response");
    assert!(key.starts_with("inv_"), "{key}");
    assert_eq!(key.len(), 4 + 64, "inv_ + 32 bytes as hex");
    assert_eq!(body["actor"]["role"], "owner");
    assert_eq!(body["actor"]["kind"], "user");
    assert_eq!(body["actor"]["email"], OWNER_EMAIL);
    assert!(body["actor"].get("password_hash").is_none(), "{body}");

    let (status, _) = send(&app, "GET", "/v1/locations", Some(key), None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn setup_with_wrong_token_is_401() {
    let app = test_app().await;
    let (status, body) = send(&app, "POST", "/v1/setup", None, Some(setup_body("wrong"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn setup_without_configured_token_is_401() {
    let app = test_app_with(labstash::Config {
        bootstrap_token: None,
        ..Default::default()
    })
    .await;
    let (status, body) = send(&app, "POST", "/v1/setup", None, Some(setup_body(""))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn setup_refuses_once_a_user_exists() {
    let app = test_app().await;
    setup_owner(&app).await;
    let (status, body) = send(&app, "POST", "/v1/setup", None, Some(setup_body(BOOTSTRAP))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

// ---- login ----

#[tokio::test]
async fn login_returns_expiring_key() {
    let (app, _) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": OWNER_EMAIL, "password": OWNER_PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["key"].as_str().unwrap().starts_with("inv_"));
    assert!(body["expires_at"].is_string(), "login keys expire: {body}");

    let (status, _) = send(&app, "GET", "/v1/locations", body["key"].as_str(), None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn login_with_wrong_password_is_401() {
    let (app, _) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": OWNER_EMAIL, "password": "not-it"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn login_with_unknown_email_is_401() {
    let (app, _) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": "nobody@example.com", "password": "whatever"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

// ---- 401: who are you? ----

#[tokio::test]
async fn missing_key_is_401() {
    let (app, _) = owner_app().await;
    let (status, body) = send(&app, "GET", "/v1/locations", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn unknown_key_is_401() {
    let (app, _) = owner_app().await;
    let fake = format!("inv_{}", "0".repeat(64));
    let (status, body) = send(&app, "GET", "/v1/locations", Some(&fake), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn revoked_key_is_401() {
    let (app, owner) = owner_app().await;
    let (status, created) =
        create_key(&app, &owner, json!({"name": "laptop", "scopes": ["read"]})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let key = created["key"].as_str().unwrap();

    let (status, _) = send(&app, "GET", "/v1/locations", Some(key), None).await;
    assert_eq!(status, StatusCode::OK, "works before revoking");

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/v1/keys/{}", created["id"]),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = send(&app, "GET", "/v1/locations", Some(key), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn expired_key_is_401() {
    let (app, owner) = owner_app().await;
    let (status, created) = create_key(
        &app,
        &owner,
        json!({"name": "old", "scopes": ["read"], "expires_at": "2000-01-01T00:00:00.000Z"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let (status, body) = send(&app, "GET", "/v1/locations", created["key"].as_str(), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn disabled_user_is_401() {
    let (app, owner) = owner_app().await;
    let (editor_id, editor_key) = user_with_role(&app, &owner, "editor").await;

    let (status, _) = send(&app, "GET", "/v1/locations", Some(&editor_key), None).await;
    assert_eq!(status, StatusCode::OK, "works before disabling");

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{editor_id}"),
        Some(&owner),
        Some(json!({"disabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["disabled_at"].is_string(), "{body}");

    let (status, body) = send(&app, "GET", "/v1/locations", Some(&editor_key), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    let (status, body) = send(
        &app,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": "editor@example.com", "password": "editor-password"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "disabled users can't log in: {body}"
    );
}

// ---- 403: you can't do that ----

#[tokio::test]
async fn viewer_can_read_but_not_write() {
    let (app, owner) = owner_app().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;

    let (status, _) = send(&app, "GET", "/v1/locations", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(&viewer),
        Some(json!({"code": "P1", "kind": "storage", "name": "Shelf 1"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn editor_can_write_locations() {
    let (app, owner) = owner_app().await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(&editor),
        Some(json!({"code": "P1", "kind": "storage", "name": "Shelf 1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn read_only_key_of_owner_cannot_write() {
    // The role allows it, the key's scopes don't: both must allow.
    let (app, owner) = owner_app().await;
    let (_, created) = create_key(&app, &owner, json!({"name": "ro", "scopes": ["read"]})).await;

    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        created["key"].as_str(),
        Some(json!({"code": "P1", "kind": "storage", "name": "Shelf 1"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn editor_cannot_manage_users() {
    let (app, owner) = owner_app().await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;

    let (status, body) = send(&app, "GET", "/v1/users", Some(&editor), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&editor),
        Some(
            json!({"kind": "user", "name": "Sneaky", "email": "s@example.com",
                    "role": "owner", "password": "pw-sneaky"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn setup_with_short_password_is_422() {
    let app = test_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/setup",
        None,
        Some(
            json!({"token": BOOTSTRAP, "name": "Owner", "email": OWNER_EMAIL, "password": "short"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}
