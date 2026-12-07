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
    send(
        app,
        "PATCH",
        &format!("/v1/locations/{id}"),
        Some(key),
        Some(body),
    )
    .await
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
    let (status, body) = create(
        &app,
        &key,
        json!({"code": "P1", "kind": "storage", "name": "Other"}),
    )
    .await;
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
    let (status, body) = create(
        &app,
        &key,
        json!({"code": "X1", "kind": "attic", "name": "Attic"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn project_and_loan_kinds_are_allowed() {
    let (app, key) = owner_app().await;
    for (code, kind) in [("LED-MATRIX", "project"), ("LOAN-ANNA", "loan")] {
        let (status, body) = create(
            &app,
            &key,
            json!({"code": code, "kind": kind, "name": code}),
        )
        .await;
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
    assert_eq!(
        body["description"], "Left wall",
        "missing field must not change"
    );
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
    let (_, bin) = create(
        &app,
        &key,
        json!({"code": "BIN", "kind": "storage", "name": "Loose bin"}),
    )
    .await;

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
    let (_, p2) = create(
        &app,
        &key,
        json!({"code": "P2", "kind": "storage", "name": "Shelf 2"}),
    )
    .await;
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

// ---- what's in a location ----

/// Puts `qty` of a new quantity item called `name` into `location`.
async fn stock_item(
    app: &Router,
    key: &str,
    name: &str,
    category: &str,
    location: &Value,
    qty: i64,
) {
    let (status, item) = send(
        app,
        "POST",
        "/v1/items",
        Some(key),
        Some(json!({"name": name, "category": category, "tracking": "quantity", "measure": "pcs"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{item}");
    let (status, op) = send(
        app,
        "POST",
        "/v1/operations",
        Some(key),
        Some(json!({
        "request_id": format!("stock-{name}"),
        "lines": [{"item_id": item["id"], "location_id": location, "delta": qty}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{op}");
}

#[tokio::test]
async fn one_position_holds_many_different_things() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;
    let (_, bin) = create(
        &app,
        &key,
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await;
    stock_item(
        &app,
        &key,
        "Resistor 10 kΩ 0805",
        "resistor",
        &bin["id"],
        100,
    )
    .await;
    stock_item(&app, &key, "ESP32-C3 SuperMini", "module", &bin["id"], 2).await;
    stock_item(&app, &key, "Servo SG90", "servo", &bin["id"], 3).await;

    let (status, location) = send(
        &app,
        "GET",
        &format!("/v1/locations/{}", bin["id"]),
        Some(&key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{location}");
    assert_eq!(location["code"], "P1-001");
    let contents: Vec<(&str, i64)> = location["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["name"].as_str().unwrap(), c["quantity"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        contents,
        [
            ("ESP32-C3 SuperMini", 2),
            ("Resistor 10 kΩ 0805", 100),
            ("Servo SG90", 3)
        ]
    );
    assert_eq!(location["contents"][0]["code"], "P1-001");
    assert_eq!(location["contents"][0]["category"], "module");
}

#[tokio::test]
async fn a_shelf_shows_what_is_in_its_bins() {
    let (app, key) = owner_app().await;
    let p1 = create_p1(&app, &key).await;
    let (_, bin1) = create(
        &app,
        &key,
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await;
    let (_, bin2) = create(
        &app,
        &key,
        json!({"parent_id": p1, "code": "P1-002", "kind": "storage", "name": "Bin 2"}),
    )
    .await;
    let (_, elsewhere) = create(
        &app,
        &key,
        json!({"code": "P2", "kind": "storage", "name": "Shelf 2"}),
    )
    .await;
    stock_item(
        &app,
        &key,
        "Resistor 10 kΩ 0805",
        "resistor",
        &bin1["id"],
        100,
    )
    .await;
    stock_item(&app, &key, "Servo SG90", "servo", &bin2["id"], 3).await;
    stock_item(&app, &key, "PLA black 1 kg", "filament", &p1, 2).await;
    stock_item(&app, &key, "Glue stick", "glue", &elsewhere["id"], 1).await;

    let (status, shelf) = send(
        &app,
        "GET",
        &format!("/v1/locations/{p1}"),
        Some(&key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{shelf}");
    let children: Vec<&str> = shelf["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(children, ["P1-001", "P1-002"]);
    let contents: Vec<(&str, &str)> = shelf["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["code"].as_str().unwrap(), c["name"].as_str().unwrap()))
        .collect();
    assert_eq!(
        contents,
        [
            ("P1", "PLA black 1 kg"),
            ("P1-001", "Resistor 10 kΩ 0805"),
            ("P1-002", "Servo SG90")
        ],
        "grouped by location, P2 not included"
    );
}

#[tokio::test]
async fn get_unknown_location_is_404() {
    let (app, key) = owner_app().await;
    let (status, body) = send(&app, "GET", "/v1/locations/9999", Some(&key), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}
