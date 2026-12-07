//! M1: locations. Done when P1 and P1-001 exist, a duplicate code is 409,
//! and an unknown parent is 422. M2 adds: no cycles, and a key is required.

mod common;

use axum::{Router, http::StatusCode};
use common::{owner_app, send};
use serde_json::{Value, json};

async fn create(app: &Router, key: &str, body: Value) -> (StatusCode, Value) {
    send(app, "POST", "/v1/locations", Some(key), Some(body)).await
}

async fn patch(app: &Router, key: &str, id: &Value, body: Value) -> (StatusCode, Value) {
    send(app, "PATCH", &format!("/v1/locations/{id}"), Some(key), Some(body)).await
}

/// Creates P1 and returns its id.
async fn create_p1(app: &Router, key: &str) -> Value {
    let (status, body) = create(
        app,
        key,
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1", "description": "Left wall"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].clone()
}

#[tokio::test]
async fn creates_top_level_location() {
    let (app, key) = owner_app().await;
    let (status, body) = create(
        &app,
        &key,
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1", "description": "Left wall"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["id"].is_i64(), "{body}");
    assert_eq!(body["parent_id"], Value::Null);
    assert_eq!(body["code"], "P1");
    assert_eq!(body["kind"], "storage");
    assert_eq!(body["name"], "Shelf 1");
    assert_eq!(body["description"], "Left wall");
}

#[tokio::test]
async fn creates_child_and_lists_both() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;

    let (status, body) = create(
        &app,
        &key,
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["parent_id"], p1);
    assert_eq!(body["description"], Value::Null);

    let (status, body) = send(&app, "GET", "/v1/locations", Some(&key), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut codes: Vec<&str> = body
        .as_array()
        .expect("list is a JSON array")
        .iter()
        .map(|l| l["code"].as_str().unwrap())
        .collect();
    codes.sort();
    assert_eq!(codes, ["P1", "P1-001"]);
}

#[tokio::test]
async fn duplicate_code_is_409() {
    let (app, key) = owner_app().await;
    create_p1(&app, &key).await;
    let (status, body) =
        create(&app, &key, json!({"code": "P1", "kind": "storage", "name": "Other"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn unknown_parent_is_422() {
    let (app, key) = owner_app().await;
    let (status, body) = create(
        &app,
        &key,
        json!({"parent_id": 9999, "code": "P9-001", "kind": "storage", "name": "Orphan"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn unknown_kind_is_422() {
    let (app, key) = owner_app().await;
    let (status, body) =
        create(&app, &key, json!({"code": "X1", "kind": "attic", "name": "Attic"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn project_and_loan_kinds_are_allowed() {
    let (app, key) = owner_app().await;
    for (code, kind) in [("LED-MATRIX", "project"), ("LOAN-ANNA", "loan")] {
        let (status, body) =
            create(&app, &key, json!({"code": code, "kind": kind, "name": code})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["kind"], kind);
    }
}

#[tokio::test]
async fn patch_changes_only_given_fields() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;

    let (status, body) = patch(&app, &key, &p1, json!({"name": "Shelf one"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Shelf one");
    assert_eq!(body["code"], "P1");
    assert_eq!(body["description"], "Left wall", "missing field must not change");
}

#[tokio::test]
async fn patch_null_clears_description() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;

    let (status, body) = patch(&app, &key, &p1, json!({"description": null})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["description"], Value::Null);
    assert_eq!(body["name"], "Shelf 1");
}

#[tokio::test]
async fn patch_sets_and_clears_parent() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;
    let (_, bin) =
        create(&app, &key, json!({"code": "BIN", "kind": "storage", "name": "Loose bin"})).await;

    let (status, body) = patch(&app, &key, &bin["id"], json!({"parent_id": p1})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["parent_id"], p1);

    let (status, body) = patch(&app, &key, &bin["id"], json!({"parent_id": null})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["parent_id"], Value::Null);
}

#[tokio::test]
async fn patch_to_unknown_parent_is_422() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;
    let (status, body) = patch(&app, &key, &p1, json!({"parent_id": 9999})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn patch_to_duplicate_code_is_409() {
    let (app, key) = owner_app().await;
    create_p1(&app, &key).await;
    let (_, p2) =
        create(&app, &key, json!({"code": "P2", "kind": "storage", "name": "Shelf 2"})).await;
    let (status, body) = patch(&app, &key, &p2["id"], json!({"code": "P1"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn patch_unknown_location_is_404() {
    let (app, key) = owner_app().await;
    let (status, body) = patch(&app, &key, &json!(9999), json!({"name": "Nothing"})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn location_cannot_be_its_own_parent() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;
    let (status, body) = patch(&app, &key, &p1, json!({"parent_id": p1})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn location_cannot_move_under_its_own_descendant() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;
    let (_, child) = create(
        &app,
        &key,
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await;
    let (_, grandchild) = create(
        &app,
        &key,
        json!({"parent_id": child["id"], "code": "P1-001-A", "kind": "storage", "name": "Tray"}),
    )
    .await;

    // P1 -> P1-001 -> P1-001-A. Putting P1 under P1-001-A would make a loop.
    let (status, body) = patch(&app, &key, &p1, json!({"parent_id": grandchild["id"]})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // Moving a leaf around inside the tree is still fine.
    let (status, body) = patch(&app, &key, &grandchild["id"], json!({"parent_id": p1})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
