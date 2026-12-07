//! M6: units (one record per thing) and levels (0 out, 1 low, 2 plenty).
//! Done when: a tool with no location or label shows as owned, grams can be
//! reduced and undone, parts in a project don't count as free.

mod common;

use axum::{Router, http::StatusCode};
use common::{owner_app, send, user_with_role};
use serde_json::{Value, json};

struct Lab {
    app: Router,
    key: String,
    shelf: i64,
    project: i64,
    /// A unit item without a measure: a soldering iron.
    iron: i64,
    /// A unit item measured in g: filament rolls tracked one by one.
    pla: i64,
    /// A level item.
    alcohol: i64,
    /// A quantity item.
    resistor: i64,
}

async fn post(app: &Router, key: &str, uri: &str, body: Value) -> Value {
    let (status, body) = send(app, "POST", uri, Some(key), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{uri}: {body}");
    body
}

async fn lab() -> Lab {
    let (app, key) = owner_app().await;
    let shelf = post(
        &app,
        &key,
        "/v1/locations",
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1"}),
    )
    .await;
    let project = post(
        &app,
        &key,
        "/v1/locations",
        json!({"code": "LED-MATRIX", "kind": "project", "name": "LED matrix"}),
    )
    .await;
    let iron = post(
        &app,
        &key,
        "/v1/items",
        json!({"name": "Soldering iron Pinecil", "category": "tool", "tracking": "unit"}),
    )
    .await;
    let pla = post(
        &app,
        &key,
        "/v1/items",
        json!({"name": "PLA black 1 kg", "category": "filament", "tracking": "unit", "measure": "g",
               "attributes": {"material": "PLA", "colour": "black", "weight": "1 kg"}}),
    )
    .await;
    let alcohol = post(
        &app,
        &key,
        "/v1/items",
        json!({"name": "Isopropyl alcohol", "category": "consumable", "tracking": "level"}),
    )
    .await;
    let resistor = post(&app, &key, "/v1/items",
        json!({"name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity", "measure": "pcs"})).await;
    Lab {
        app,
        key,
        shelf: shelf["id"].as_i64().unwrap(),
        project: project["id"].as_i64().unwrap(),
        iron: iron["id"].as_i64().unwrap(),
        pla: pla["id"].as_i64().unwrap(),
        alcohol: alcohol["id"].as_i64().unwrap(),
        resistor: resistor["id"].as_i64().unwrap(),
    }
}

impl Lab {
    async fn add_unit(&self, item: i64, body: Value) -> (StatusCode, Value) {
        send(
            &self.app,
            "POST",
            &format!("/v1/items/{item}/units"),
            Some(&self.key),
            Some(body),
        )
        .await
    }

    async fn add_unit_ok(&self, item: i64, body: Value) -> Value {
        let (status, unit) = self.add_unit(item, body).await;
        assert_eq!(status, StatusCode::CREATED, "{unit}");
        unit
    }

    async fn operate(&self, request_id: &str, body: Value) -> (StatusCode, Value) {
        let mut body = body;
        body["request_id"] = json!(request_id);
        send(
            &self.app,
            "POST",
            "/v1/operations",
            Some(&self.key),
            Some(body),
        )
        .await
    }

    async fn change_unit(&self, request_id: &str, change: Value) -> (StatusCode, Value) {
        self.operate(request_id, json!({"unit_changes": [change]}))
            .await
    }

    async fn undo(&self, op: &Value, request_id: &str) -> (StatusCode, Value) {
        send(
            &self.app,
            "POST",
            &format!("/v1/operations/{}/undo", op["id"]),
            Some(&self.key),
            Some(json!({"request_id": request_id})),
        )
        .await
    }

    async fn item(&self, id: i64) -> Value {
        let (status, item) = send(
            &self.app,
            "GET",
            &format!("/v1/items/{id}"),
            Some(&self.key),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{item}");
        item
    }
}

// ---- units ----

#[tokio::test]
async fn a_tool_with_no_location_or_label_shows_as_owned() {
    let lab = lab().await;
    let unit = lab.add_unit_ok(lab.iron, json!({})).await;
    assert_eq!(unit["item_id"], lab.iron);
    assert_eq!(unit["location_id"], Value::Null);
    assert_eq!(unit["label"], Value::Null);
    assert_eq!(unit["status"], "ok");

    let item = lab.item(lab.iron).await;
    assert_eq!(item["total"], 1, "{item}");
    assert_eq!(item["free"], 1, "owned and available: {item}");
    assert_eq!(item["units"].as_array().unwrap().len(), 1);
    assert_eq!(item["units"][0]["id"], unit["id"]);
}

#[tokio::test]
async fn units_are_listed_per_item() {
    let lab = lab().await;
    lab.add_unit_ok(
        lab.pla,
        json!({"label": "PLA-BK-01", "location_id": lab.shelf, "remaining": 1000}),
    )
    .await;
    lab.add_unit_ok(
        lab.pla,
        json!({"label": "PLA-BK-02", "location_id": lab.shelf, "remaining": 1000}),
    )
    .await;
    let (status, units) = send(
        &lab.app,
        "GET",
        &format!("/v1/items/{}/units", lab.pla),
        Some(&lab.key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{units}");
    let labels: Vec<&str> = units
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["PLA-BK-01", "PLA-BK-02"]);
    assert_eq!(units[0]["code"], "P1", "units show where they are");
}

#[tokio::test]
async fn adding_units_checks_the_item_and_values() {
    let lab = lab().await;
    let (status, body) = lab.add_unit(lab.resistor, json!({})).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "not a unit item: {body}"
    );

    let (status, body) = lab.add_unit(lab.iron, json!({"remaining": 5})).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "remaining needs a measure: {body}"
    );

    let (status, body) = lab.add_unit(lab.pla, json!({"remaining": -1})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body) = lab.add_unit(lab.iron, json!({"location_id": 9999})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body) = lab.add_unit(9999, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    lab.add_unit_ok(lab.iron, json!({"label": "IRON-1"})).await;
    let (status, body) = lab.add_unit(lab.iron, json!({"label": "IRON-1"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "labels are unique: {body}");
}

#[tokio::test]
async fn grams_can_be_reduced_and_undone() {
    let lab = lab().await;
    let roll = lab
        .add_unit_ok(
            lab.pla,
            json!({"label": "PLA-BK-01", "location_id": lab.shelf, "remaining": 1000}),
        )
        .await;

    let (status, op) = lab
        .change_unit("print-1", json!({"unit_id": roll["id"], "remaining": 640}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{op}");
    assert_eq!(op["unit_changes"][0]["from_remaining"], 1000);
    assert_eq!(op["unit_changes"][0]["to_remaining"], 640);
    assert_eq!(lab.item(lab.pla).await["units"][0]["remaining"], 640);

    let (status, undo) = lab.undo(&op, "undo-print-1").await;
    assert_eq!(status, StatusCode::CREATED, "{undo}");
    assert_eq!(lab.item(lab.pla).await["units"][0]["remaining"], 1000);
}

#[tokio::test]
async fn units_in_projects_or_broken_are_not_free() {
    let lab = lab().await;
    let a = lab
        .add_unit_ok(
            lab.iron,
            json!({"label": "IRON-1", "location_id": lab.shelf}),
        )
        .await;
    let b = lab.add_unit_ok(lab.iron, json!({"label": "IRON-2"})).await;
    let c = lab.add_unit_ok(lab.iron, json!({"label": "IRON-3"})).await;

    lab.change_unit(
        "u1",
        json!({"unit_id": a["id"], "location_id": lab.project}),
    )
    .await;
    lab.change_unit("u2", json!({"unit_id": b["id"], "status": "broken"}))
        .await;
    let item = lab.item(lab.iron).await;
    assert_eq!(
        (item["total"].as_i64(), item["free"].as_i64()),
        (Some(3), Some(1)),
        "{item}"
    );

    lab.change_unit("u3", json!({"unit_id": c["id"], "status": "retired"}))
        .await;
    let item = lab.item(lab.iron).await;
    assert_eq!(
        (item["total"].as_i64(), item["free"].as_i64()),
        (Some(2), Some(0)),
        "retired don't count: {item}"
    );
}

#[tokio::test]
async fn null_location_means_owned_but_nowhere_in_particular() {
    let lab = lab().await;
    let unit = lab
        .add_unit_ok(lab.iron, json!({"location_id": lab.shelf}))
        .await;
    let (status, op) = lab
        .change_unit("u1", json!({"unit_id": unit["id"], "location_id": null}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{op}");
    assert_eq!(op["unit_changes"][0]["from_location_id"], lab.shelf);
    assert_eq!(op["unit_changes"][0]["to_location_id"], Value::Null);

    // Leaving location_id out leaves it alone.
    lab.change_unit(
        "u2",
        json!({"unit_id": unit["id"], "location_id": lab.shelf}),
    )
    .await;
    let (status, op) = lab
        .change_unit("u3", json!({"unit_id": unit["id"], "status": "broken"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{op}");
    assert_eq!(
        lab.item(lab.iron).await["units"][0]["location_id"],
        lab.shelf
    );
}

#[tokio::test]
async fn undo_restores_a_unit_and_refuses_if_it_changed_since() {
    let lab = lab().await;
    let unit = lab
        .add_unit_ok(lab.iron, json!({"location_id": lab.shelf}))
        .await;
    let (_, moved) = lab
        .change_unit(
            "u1",
            json!({"unit_id": unit["id"], "location_id": lab.project}),
        )
        .await;
    let (_, broke) = lab
        .change_unit("u2", json!({"unit_id": unit["id"], "status": "broken"}))
        .await;

    // The move can't be undone while a later change is on top of it.
    let (status, body) = lab.undo(&moved, "undo-1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (status, _) = lab.undo(&broke, "undo-2").await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = lab.undo(&moved, "undo-1b").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let restored = &lab.item(lab.iron).await["units"][0];
    assert_eq!(
        (
            restored["location_id"].as_i64(),
            restored["status"].as_str()
        ),
        (Some(lab.shelf), Some("ok"))
    );
}

#[tokio::test]
async fn bad_unit_changes_are_refused() {
    let lab = lab().await;
    let iron = lab.add_unit_ok(lab.iron, json!({})).await;
    for (change, why) in [
        (json!({"unit_id": 9999, "status": "broken"}), "unknown unit"),
        (json!({"unit_id": iron["id"], "remaining": 5}), "no measure"),
        (
            json!({"unit_id": iron["id"], "status": "lost"}),
            "unknown status",
        ),
        (
            json!({"unit_id": iron["id"], "location_id": 9999}),
            "unknown location",
        ),
        (json!({"unit_id": iron["id"]}), "nothing to change"),
    ] {
        let (status, body) = lab.change_unit("bad", change).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}: {body}");
    }
    let roll = lab.add_unit_ok(lab.pla, json!({"remaining": 100})).await;
    let (status, body) = lab
        .change_unit("neg", json!({"unit_id": roll["id"], "remaining": -5}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn units_move_with_unit_changes_not_lines() {
    let lab = lab().await;
    let (status, body) = lab
        .operate(
            "x",
            json!({"lines": [{"item_id": lab.iron, "location_id": lab.shelf, "delta": 1}]}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn unit_change_retry_applies_once() {
    let lab = lab().await;
    let roll = lab.add_unit_ok(lab.pla, json!({"remaining": 1000})).await;
    let change = json!({"unit_id": roll["id"], "remaining": 900});
    let (_, first) = lab.change_unit("p1", change.clone()).await;
    let (status, again) = lab.change_unit("p1", change).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["id"], first["id"]);
}

#[tokio::test]
async fn viewer_cannot_add_or_change_units() {
    let lab = lab().await;
    let unit = lab.add_unit_ok(lab.iron, json!({})).await;
    let (_, viewer) = user_with_role(&lab.app, &lab.key, "viewer").await;
    let (status, _) = send(
        &lab.app,
        "POST",
        &format!("/v1/items/{}/units", lab.iron),
        Some(&viewer),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&lab.app, "POST", "/v1/operations", Some(&viewer),
        Some(json!({"request_id": "v", "unit_changes": [{"unit_id": unit["id"], "status": "broken"}]}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &lab.app,
        "GET",
        &format!("/v1/items/{}/units", lab.iron),
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "viewers can look");
}

// ---- free vs total ----

#[tokio::test]
async fn parts_in_a_project_dont_count_as_free() {
    let lab = lab().await;
    lab.operate(
        "add",
        json!({"lines": [{"item_id": lab.resistor, "location_id": lab.shelf, "delta": 100}]}),
    )
    .await;
    lab.operate(
        "use",
        json!({"lines": [
        {"item_id": lab.resistor, "location_id": lab.shelf, "delta": -20},
        {"item_id": lab.resistor, "location_id": lab.project, "delta": 20}]}),
    )
    .await;
    let item = lab.item(lab.resistor).await;
    assert_eq!(
        (item["total"].as_i64(), item["free"].as_i64()),
        (Some(100), Some(80)),
        "{item}"
    );
    assert_eq!(item["units"], json!([]));
}

// ---- levels ----

#[tokio::test]
async fn levels_change_by_operations_within_0_to_2() {
    let lab = lab().await;
    let line = |delta: i64| json!({"lines": [{"item_id": lab.alcohol, "location_id": lab.shelf, "delta": delta}]});

    let (status, op) = lab.operate("full", line(2)).await;
    assert_eq!(status, StatusCode::CREATED, "{op}");
    assert_eq!(lab.item(lab.alcohol).await["free"], 2);

    let (status, body) = lab.operate("too-much", line(1)).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "levels stop at 2: {body}"
    );

    let (status, low) = lab.operate("low", line(-1)).await;
    assert_eq!(status, StatusCode::CREATED, "{low}");
    lab.undo(&low, "undo-low").await;
    assert_eq!(lab.item(lab.alcohol).await["free"], 2);
}
