//! M7: what the UI needs around sign-in. GET /v1/me says who the key belongs to and
//! what it may do; POST /v1/logout revokes the calling key.
//! Done when: a friend can sign in from the UI and a viewer cannot change anything.

mod common;

use axum::{Router, http::StatusCode};
use common::{OWNER_EMAIL, create_key, owner_app, send, user_with_role};
use serde_json::{Value, json};

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}

async fn post(app: &Router, key: &str, uri: &str, body: Value) -> Value {
    let (status, body) = send(app, "POST", uri, Some(key), Some(body)).await;
    assert!(status.is_success(), "POST {uri} answered {status}: {body}");
    body
}

#[tokio::test]
async fn a_friend_signs_in_and_sees_who_they_are() {
    let (app, owner) = owner_app().await;
    let (id, key) = user_with_role(&app, &owner, "editor").await;

    let (status, me) = send(&app, "GET", "/v1/me", Some(&key), None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["actor"]["id"], id);
    assert_eq!(me["actor"]["name"], "editor");
    assert_eq!(me["actor"]["email"], "editor@example.com");
    assert_eq!(me["actor"]["role"], "editor");
    assert!(me["actor"].get("password_hash").is_none());
    assert!(me["key"]["id"].is_i64());
    assert!(me["key"]["expires_at"].is_string(), "login keys expire");
    assert!(
        me["key"].get("key").is_none(),
        "the secret is never shown again"
    );
    assert_eq!(
        strings(&me["permissions"]),
        ["read", "stock:write", "catalog:write"]
    );
}

#[tokio::test]
async fn viewer_permissions_are_read_only() {
    let (app, owner) = owner_app().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;
    let (_, me) = send(&app, "GET", "/v1/me", Some(&viewer), None).await;
    assert_eq!(me["actor"]["role"], "viewer");
    assert_eq!(strings(&me["permissions"]), ["read"]);
}

#[tokio::test]
async fn permissions_are_what_both_role_and_key_allow() {
    let (app, owner) = owner_app().await;
    let (_, me) = send(&app, "GET", "/v1/me", Some(&owner), None).await;
    assert_eq!(me["actor"]["email"], OWNER_EMAIL);
    assert_eq!(
        strings(&me["permissions"]),
        ["read", "stock:write", "catalog:write", "admin"]
    );

    let (_, created) = create_key(
        &app,
        &owner,
        json!({"name": "read only", "scopes": ["read"]}),
    )
    .await;
    let read_only = created["key"].as_str().unwrap();
    let (_, me) = send(&app, "GET", "/v1/me", Some(read_only), None).await;
    assert_eq!(me["actor"]["role"], "owner");
    assert_eq!(me["key"]["name"], "read only");
    assert_eq!(strings(&me["key"]["scopes"]), ["read"]);
    assert_eq!(strings(&me["permissions"]), ["read"]);
}

#[tokio::test]
async fn me_without_a_key_is_401() {
    let (app, _) = owner_app().await;
    let (status, _) = send(&app, "GET", "/v1/me", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_revokes_only_the_calling_key() {
    let (app, owner) = owner_app().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;
    let (_, created) =
        create_key(&app, &viewer, json!({"name": "phone", "scopes": ["read"]})).await;
    let phone = created["key"].as_str().unwrap().to_string();

    let (status, body) = send(&app, "POST", "/v1/logout", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, _) = send(&app, "GET", "/v1/me", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(&app, "GET", "/v1/me", Some(&phone), None).await;
    assert_eq!(status, StatusCode::OK, "other keys keep working");
}

#[tokio::test]
async fn logout_without_a_key_is_401() {
    let (app, _) = owner_app().await;
    let (status, _) = send(&app, "POST", "/v1/logout", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_viewer_cannot_change_anything() {
    let (app, owner) = owner_app().await;
    let (viewer_id, viewer) = user_with_role(&app, &owner, "viewer").await;
    let (editor_id, _) = user_with_role(&app, &owner, "editor").await;

    // Something of everything, made by the owner.
    let shelf = post(
        &app,
        &owner,
        "/v1/locations",
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1"}),
    )
    .await["id"]
        .clone();
    let resistor = post(&app, &owner, "/v1/items",
        json!({"name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity", "measure": "pcs"}))
        .await["id"].clone();
    let iron = post(
        &app,
        &owner,
        "/v1/items",
        json!({"name": "Soldering iron Pinecil", "category": "tool", "tracking": "unit"}),
    )
    .await["id"]
        .clone();
    let op = post(&app, &owner, "/v1/operations",
        json!({"request_id": "seed", "lines": [{"item_id": resistor, "location_id": shelf, "delta": 50}]}))
        .await["id"].clone();
    let (_, owner_keys) = send(&app, "GET", "/v1/keys", Some(&owner), None).await;
    let owner_key_id = owner_keys[0]["id"].clone();

    let (_, before_items) = send(&app, "GET", "/v1/items", Some(&owner), None).await;
    let (_, before_locations) = send(&app, "GET", "/v1/locations", Some(&owner), None).await;
    let (_, before_ops) = send(&app, "GET", "/v1/operations", Some(&owner), None).await;

    let writes: Vec<(&str, String, Value)> = vec![
        (
            "POST",
            "/v1/locations".into(),
            json!({"code": "P2", "kind": "storage", "name": "Shelf 2"}),
        ),
        (
            "PATCH",
            format!("/v1/locations/{shelf}"),
            json!({"name": "Renamed"}),
        ),
        (
            "POST",
            "/v1/items".into(),
            json!({"name": "Capacitor 100 nF 50 V 0805", "category": "capacitor", "tracking": "quantity", "measure": "pcs"}),
        ),
        (
            "PATCH",
            format!("/v1/items/{resistor}"),
            json!({"min_quantity": 5}),
        ),
        (
            "PATCH",
            format!("/v1/items/{resistor}"),
            json!({"archived": true}),
        ),
        (
            "POST",
            format!("/v1/items/{iron}/units"),
            json!({"label": "IRON-1"}),
        ),
        (
            "POST",
            "/v1/operations".into(),
            json!({"request_id": "v1", "lines": [{"item_id": resistor, "location_id": shelf, "delta": -10}]}),
        ),
        (
            "POST",
            format!("/v1/operations/{op}/undo"),
            json!({"request_id": "v2"}),
        ),
        (
            "POST",
            "/v1/users".into(),
            json!({"kind": "user", "name": "Mallory", "email": "m@example.com", "role": "owner", "password": "password123"}),
        ),
        (
            "PATCH",
            format!("/v1/users/{viewer_id}"),
            json!({"role": "owner"}),
        ),
        (
            "PATCH",
            format!("/v1/users/{editor_id}"),
            json!({"disabled": true}),
        ),
        (
            "POST",
            "/v1/keys".into(),
            json!({"name": "sneaky", "scopes": ["read", "stock:write"]}),
        ),
        ("DELETE", format!("/v1/keys/{owner_key_id}"), Value::Null),
    ];
    for (method, uri, body) in writes {
        let body = (!body.is_null()).then_some(body);
        let (status, response) = send(&app, method, &uri, Some(&viewer), body).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "viewer {method} {uri}: {response}"
        );
    }

    let (_, after_items) = send(&app, "GET", "/v1/items", Some(&owner), None).await;
    let (_, after_locations) = send(&app, "GET", "/v1/locations", Some(&owner), None).await;
    let (_, after_ops) = send(&app, "GET", "/v1/operations", Some(&owner), None).await;
    assert_eq!(before_items, after_items);
    assert_eq!(before_locations, after_locations);
    assert_eq!(before_ops, after_ops);
    let (status, _) = send(&app, "GET", "/v1/me", Some(&owner), None).await;
    assert_eq!(status, StatusCode::OK, "the owner's key still works");
}
