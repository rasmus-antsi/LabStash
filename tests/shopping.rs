//! M6: the shopping list, from minimum quantities and levels.

mod common;

use axum::{Router, http::StatusCode};
use common::{owner_app, send, user_with_role};
use serde_json::{Value, json};

async fn post(app: &Router, key: &str, uri: &str, body: Value) -> Value {
    let (status, body) = send(app, "POST", uri, Some(key), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{uri}: {body}");
    body
}

async fn item(app: &Router, key: &str, name: &str, tracking: &str, min: Option<i64>) -> i64 {
    let mut body = json!({"name": name, "category": "test", "tracking": tracking});
    if tracking == "quantity" {
        body["measure"] = json!("pcs");
    }
    if let Some(min) = min {
        body["min_quantity"] = json!(min);
    }
    post(app, key, "/v1/items", body).await["id"]
        .as_i64()
        .unwrap()
}

async fn stock(app: &Router, key: &str, request_id: &str, item: i64, location: i64, delta: i64) {
    post(
        app,
        key,
        "/v1/operations",
        json!({"request_id": request_id,
        "lines": [{"item_id": item, "location_id": location, "delta": delta}]}),
    )
    .await;
}

/// The shopping list as (name, need), in order.
async fn shopping(app: &Router, key: &str) -> Vec<(String, Value)> {
    let (status, list) = send(app, "GET", "/v1/shopping-list", Some(key), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list.as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap().to_string(), e["need"].clone()))
        .collect()
}

#[tokio::test]
async fn the_list_shows_what_is_below_its_minimum_or_running_low() {
    let (app, key) = owner_app().await;
    let shelf = post(
        &app,
        &key,
        "/v1/locations",
        json!({"code": "P1", "kind": "storage", "name": "Shelf"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    let project = post(
        &app,
        &key,
        "/v1/locations",
        json!({"code": "PRJ", "kind": "project", "name": "Project"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();

    // Quantity: 100 in stock but 20 are in a project, so 80 free, minimum 90.
    let resistors = item(&app, &key, "Resistor 10 kΩ 0805", "quantity", Some(90)).await;
    stock(&app, &key, "r1", resistors, shelf, 100).await;
    post(
        &app,
        &key,
        "/v1/operations",
        json!({"request_id": "r2", "lines": [
        {"item_id": resistors, "location_id": shelf, "delta": -20},
        {"item_id": resistors, "location_id": project, "delta": 20}]}),
    )
    .await;

    // Quantity above its minimum: not listed.
    let caps = item(
        &app,
        &key,
        "Capacitor 100 nF 50 V 0805",
        "quantity",
        Some(50),
    )
    .await;
    stock(&app, &key, "c1", caps, shelf, 200).await;

    // Quantity without a minimum: never listed.
    item(&app, &key, "Servo SG90", "quantity", None).await;

    // Levels: low and out are listed, plenty isn't.
    let ipa = item(&app, &key, "Isopropyl alcohol", "level", None).await;
    stock(&app, &key, "l1", ipa, shelf, 1).await;
    item(&app, &key, "Flux", "level", None).await; // never stocked: out
    let glue = item(&app, &key, "Glue stick", "level", None).await;
    stock(&app, &key, "l2", glue, shelf, 2).await;

    // Units: one working iron tip, want two.
    let tips = item(&app, &key, "Iron tip TS-B2", "unit", Some(2)).await;
    post(&app, &key, &format!("/v1/items/{tips}/units"), json!({})).await;

    // Archived items are never listed.
    let old = item(&app, &key, "Old part", "quantity", Some(10)).await;
    send(
        &app,
        "PATCH",
        &format!("/v1/items/{old}"),
        Some(&key),
        Some(json!({"archived": true})),
    )
    .await;

    assert_eq!(
        shopping(&app, &key).await,
        vec![
            ("Flux".to_string(), Value::Null),
            ("Iron tip TS-B2".to_string(), json!(1)),
            ("Isopropyl alcohol".to_string(), Value::Null),
            ("Resistor 10 kΩ 0805".to_string(), json!(10)),
        ]
    );
}

#[tokio::test]
async fn entries_say_why() {
    let (app, key) = owner_app().await;
    let resistors = item(&app, &key, "Resistor 10 kΩ 0805", "quantity", Some(50)).await;
    let (_, list) = send(&app, "GET", "/v1/shopping-list", Some(&key), None).await;
    let entry = &list[0];
    assert_eq!(entry["item_id"], resistors);
    assert_eq!(entry["tracking"], "quantity");
    assert_eq!(entry["min_quantity"], 50);
    assert_eq!(entry["free"], 0);
    assert_eq!(entry["need"], 50);
}

#[tokio::test]
async fn viewers_can_read_the_list() {
    let (app, owner) = owner_app().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;
    let (status, _) = send(&app, "GET", "/v1/shopping-list", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&app, "GET", "/v1/shopping-list", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
