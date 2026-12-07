//! M2: users (admin only). Passwords are Argon2 and never returned.

mod common;

use axum::http::StatusCode;
use common::{owner_app, send, user_with_role};
use serde_json::json;

#[tokio::test]
async fn owner_creates_and_lists_users_without_password_hashes() {
    let (app, owner) = owner_app().await;
    let (status, user) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(
            json!({"kind": "user", "name": "Friend", "email": "friend@example.com",
                    "role": "viewer", "password": "friend-password"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    assert!(user["id"].is_i64());
    assert_eq!(user["role"], "viewer");
    assert_eq!(user["disabled_at"], serde_json::Value::Null);
    assert!(user.get("password_hash").is_none(), "{user}");
    assert!(user.get("password").is_none(), "{user}");

    let (status, list) = send(&app, "GET", "/v1/users", Some(&owner), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let users = list.as_array().unwrap();
    assert_eq!(users.len(), 2, "owner + friend: {list}");
    assert!(!list.to_string().contains("password"), "{list}");
}

#[tokio::test]
async fn duplicate_email_is_409() {
    let (app, owner) = owner_app().await;
    let body = json!({"kind": "user", "name": "A", "email": "a@example.com",
                      "role": "viewer", "password": "pw-aaaaaa"});
    let (status, _) = send(&app, "POST", "/v1/users", Some(&owner), Some(body.clone())).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, resp) = send(&app, "POST", "/v1/users", Some(&owner), Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{resp}");
}

#[tokio::test]
async fn unknown_role_is_422() {
    let (app, owner) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(
            json!({"kind": "user", "name": "A", "email": "a@example.com",
                    "role": "superuser", "password": "pw-aaaaaa"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn patch_changes_role_and_reenables() {
    let (app, owner) = owner_app().await;
    let (viewer_id, viewer_key) = user_with_role(&app, &owner, "viewer").await;
    let uri = format!("/v1/users/{viewer_id}");

    let (status, body) = send(
        &app,
        "PATCH",
        &uri,
        Some(&owner),
        Some(json!({"role": "editor"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["role"], "editor");

    // The same key now writes, because permissions are checked on each request.
    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(&viewer_key),
        Some(json!({"code": "P1", "kind": "storage", "name": "Shelf 1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, _) = send(
        &app,
        "PATCH",
        &uri,
        Some(&owner),
        Some(json!({"disabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &app,
        "PATCH",
        &uri,
        Some(&owner),
        Some(json!({"disabled": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["disabled_at"], serde_json::Value::Null);

    let (status, _) = send(&app, "GET", "/v1/locations", Some(&viewer_key), None).await;
    assert_eq!(status, StatusCode::OK, "re-enabled user's key works again");
}

#[tokio::test]
async fn patch_unknown_user_is_404() {
    let (app, owner) = owner_app().await;
    let (status, body) = send(
        &app,
        "PATCH",
        "/v1/users/9999",
        Some(&owner),
        Some(json!({"role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ---- weak-spot fixes after M2 ----

#[tokio::test]
async fn cannot_disable_the_last_owner() {
    let (app, owner) = owner_app().await;
    let (status, body) = send(
        &app,
        "PATCH",
        "/v1/users/1",
        Some(&owner),
        Some(json!({"disabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, _) = send(&app, "GET", "/v1/users", Some(&owner), None).await;
    assert_eq!(status, StatusCode::OK, "owner still works");
}

#[tokio::test]
async fn cannot_demote_the_last_owner() {
    let (app, owner) = owner_app().await;
    let (status, body) = send(
        &app,
        "PATCH",
        "/v1/users/1",
        Some(&owner),
        Some(json!({"role": "editor"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn can_demote_an_owner_when_another_owner_is_active() {
    let (app, owner) = owner_app().await;
    let (second_id, _) = user_with_role(&app, &owner, "owner").await;

    let (status, body) = send(
        &app,
        "PATCH",
        "/v1/users/1",
        Some(&owner),
        Some(json!({"role": "editor"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The first owner's key lost admin along with the role.
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{second_id}"),
        Some(&owner),
        Some(json!({"disabled": true})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "first owner is an editor now: {body}"
    );
}

#[tokio::test]
async fn disabled_owner_does_not_count_as_active() {
    let (app, owner) = owner_app().await;
    let (second_id, second_key) = user_with_role(&app, &owner, "owner").await;
    let (status, _) = send(
        &app,
        "PATCH",
        "/v1/users/1",
        Some(&second_key),
        Some(json!({"disabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "two owners, disabling one is fine");

    // Second owner is now the only active one.
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/v1/users/{second_id}"),
        Some(&second_key),
        Some(json!({"role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn short_password_is_422() {
    let (app, owner) = owner_app().await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(
            json!({"kind": "user", "name": "A", "email": "a@example.com",
                    "role": "viewer", "password": "short"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}
