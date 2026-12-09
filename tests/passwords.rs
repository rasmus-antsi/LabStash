//! v1.0: people change their own password; an admin can reset anyone's.
//! Either way the person's other sign-ins (login keys) end; named API keys stay.

mod common;

use axum::{Router, http::StatusCode};
use common::{create_key, owner_app, send, user_with_role};
use serde_json::{Value, json};

async fn login(app: &Router, email: &str, password: &str) -> (StatusCode, Value) {
    send(
        app,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": email, "password": password})),
    )
    .await
}

async fn works(app: &Router, key: &str) -> bool {
    send(app, "GET", "/v1/me", Some(key), None).await.0 == StatusCode::OK
}

#[tokio::test]
async fn a_user_changes_their_own_password() {
    let (app, owner) = owner_app().await;
    let (_, key) = user_with_role(&app, &owner, "viewer").await;
    let (_, other_login) = login(&app, "viewer@example.com", "viewer-password").await;
    let other_login = other_login["key"].as_str().unwrap().to_string();
    let (_, named) = create_key(&app, &key, json!({"name": "script", "scopes": ["read"]})).await;
    let named = named["key"].as_str().unwrap().to_string();

    let (status, body) = send(
        &app,
        "POST",
        "/v1/me/password",
        Some(&key),
        Some(json!({"current_password": "viewer-password", "new_password": "a-new-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, _) = login(&app, "viewer@example.com", "viewer-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the old password is gone");
    let (status, _) = login(&app, "viewer@example.com", "a-new-password").await;
    assert_eq!(status, StatusCode::OK);

    assert!(
        works(&app, &key).await,
        "the key that changed it stays signed in"
    );
    assert!(!works(&app, &other_login).await, "other sign-ins end");
    assert!(works(&app, &named).await, "named API keys keep working");
}

#[tokio::test]
async fn wrong_current_password_is_422_and_changes_nothing() {
    let (app, owner) = owner_app().await;
    let (_, key) = user_with_role(&app, &owner, "editor").await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/me/password",
        Some(&key),
        Some(json!({"current_password": "guess", "new_password": "a-new-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["error"].as_str().unwrap().contains("current_password"),
        "{body}"
    );
    let (status, _) = login(&app, "editor@example.com", "editor-password").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn short_new_password_is_422() {
    let (app, owner) = owner_app().await;
    let (_, key) = user_with_role(&app, &owner, "editor").await;
    let (status, _) = send(
        &app,
        "POST",
        "/v1/me/password",
        Some(&key),
        Some(json!({"current_password": "editor-password", "new_password": "short"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn agents_have_no_password_to_change() {
    let (app, owner) = owner_app().await;
    let (_, agent) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(json!({"kind": "agent", "name": "Claude", "role": "editor"})),
    )
    .await;
    let (_, key) = create_key(
        &app,
        &owner,
        json!({"name": "claude", "scopes": ["read"], "actor_id": agent["id"]}),
    )
    .await;
    let (status, _) = send(
        &app,
        "POST",
        "/v1/me/password",
        Some(key["key"].as_str().unwrap()),
        Some(json!({"current_password": "anything", "new_password": "a-new-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn admin_resets_a_password_and_ends_their_sign_ins() {
    let (app, owner) = owner_app().await;
    let (id, key) = user_with_role(&app, &owner, "editor").await;

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{id}"),
        Some(&owner),
        Some(json!({"password": "reset-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("password").is_none() && body.get("password_hash").is_none());

    assert!(!works(&app, &key).await, "their sign-ins end");
    let (status, _) = login(&app, "editor@example.com", "editor-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = login(&app, "editor@example.com", "reset-password").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn only_admins_reset_passwords() {
    let (app, owner) = owner_app().await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;
    let (viewer_id, _) = user_with_role(&app, &owner, "viewer").await;
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{viewer_id}"),
        Some(&editor),
        Some(json!({"password": "reset-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn reset_password_rules() {
    let (app, owner) = owner_app().await;
    let (id, _) = user_with_role(&app, &owner, "viewer").await;
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{id}"),
        Some(&owner),
        Some(json!({"password": "short"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "too short");

    let (_, agent) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(json!({"kind": "agent", "name": "Claude", "role": "editor"})),
    )
    .await;
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{}", agent["id"]),
        Some(&owner),
        Some(json!({"password": "agent-password"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "agents use keys only"
    );
}
