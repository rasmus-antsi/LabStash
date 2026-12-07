//! M2: API keys. Shown once, stored hashed, scoped, revocable.

mod common;

use axum::http::StatusCode;
use common::{create_key, owner_app, send, user_with_role};
use serde_json::json;

#[tokio::test]
async fn create_returns_key_once_and_list_never_shows_it() {
    let (app, owner) = owner_app().await;
    let (status, created) = create_key(
        &app,
        &owner,
        json!({"name": "laptop", "scopes": ["read", "stock:write"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert!(created["id"].is_i64(), "{created}");
    assert_eq!(created["name"], "laptop");
    assert_eq!(created["scopes"], json!(["read", "stock:write"]));
    let secret = created["key"].as_str().expect("key shown on create");

    let (status, list) = send(&app, "GET", "/v1/keys", Some(&owner), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let keys = list.as_array().expect("list is a JSON array");
    assert!(keys.iter().any(|k| k["name"] == "laptop"), "{list}");
    for k in keys {
        assert!(k.get("key").is_none(), "secret leaked: {k}");
        assert!(k.get("key_hash").is_none(), "hash leaked: {k}");
    }
    assert!(!list.to_string().contains(secret), "secret leaked in list");
}

#[tokio::test]
async fn unknown_scope_is_422() {
    let (app, owner) = owner_app().await;
    let (status, body) = create_key(
        &app,
        &owner,
        json!({"name": "x", "scopes": ["read", "everything"]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn key_cannot_mint_a_key_with_more_scopes() {
    let (app, owner) = owner_app().await;
    let (_, ro) = create_key(&app, &owner, json!({"name": "ro", "scopes": ["read"]})).await;

    let (status, body) = create_key(
        &app,
        ro["key"].as_str().unwrap(),
        json!({"name": "escalate", "scopes": ["read", "admin"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // Same or fewer scopes is fine.
    let (status, body) = create_key(
        &app,
        ro["key"].as_str().unwrap(),
        json!({"name": "ro2", "scopes": ["read"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn list_shows_only_own_keys_for_non_admin() {
    let (app, owner) = owner_app().await;
    create_key(
        &app,
        &owner,
        json!({"name": "owner-laptop", "scopes": ["read"]}),
    )
    .await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;

    let (status, list) = send(&app, "GET", "/v1/keys", Some(&editor), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(
        !list
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["name"] == "owner-laptop"),
        "editor sees owner's key: {list}"
    );
}

#[tokio::test]
async fn non_admin_cannot_revoke_someone_elses_key() {
    let (app, owner) = owner_app().await;
    let (_, owners_key) = create_key(
        &app,
        &owner,
        json!({"name": "owner-laptop", "scopes": ["read"]}),
    )
    .await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/v1/keys/{}", owners_key["id"]),
        Some(&editor),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, _) = send(
        &app,
        "GET",
        "/v1/locations",
        owners_key["key"].as_str(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "key must still work");
}

#[tokio::test]
async fn revoke_unknown_key_is_404() {
    let (app, owner) = owner_app().await;
    let (status, body) = send(&app, "DELETE", "/v1/keys/9999", Some(&owner), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn admin_can_create_key_for_agent_actor() {
    // How Claude gets its key: owner creates an agent actor, then a key for it.
    let (app, owner) = owner_app().await;
    let (status, agent) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(json!({"kind": "agent", "name": "Claude", "role": "editor"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    assert_eq!(agent["kind"], "agent");

    let (status, created) = create_key(
        &app,
        &owner,
        json!({"name": "claude-connector", "actor_id": agent["id"],
               "scopes": ["read", "stock:write", "catalog:write"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let claude = created["key"].as_str().unwrap();

    let (status, body) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(claude),
        Some(json!({"code": "P1", "kind": "storage", "name": "Shelf 1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = send(&app, "GET", "/v1/users", Some(claude), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "agent is not admin: {body}");
}

#[tokio::test]
async fn non_admin_cannot_create_key_for_someone_else() {
    let (app, owner) = owner_app().await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;
    let (viewer_id, _) = user_with_role(&app, &owner, "viewer").await;

    let (status, body) = create_key(
        &app,
        &editor,
        json!({"name": "for-viewer", "actor_id": viewer_id, "scopes": ["read"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}
