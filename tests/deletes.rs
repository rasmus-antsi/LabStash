//! M9: deleting items and locations.
//! Done when: an item can be deleted with its stock, units and history lines; an empty
//! location can be deleted and a non-empty one is 409; an operation that lost lines to a
//! delete can't be undone (409); export and import still work afterwards.

mod common;

use axum::{Router, http::StatusCode};
use common::{owner_app, send, user_with_role};
use serde_json::{Value, json};

/// Shelf P1 with bin P1-001, a project, resistors (20 in the bin) and a soldering
/// iron unit in the bin.
struct Lab {
    app: Router,
    key: String,
    p1: i64,
    bin: i64,
    project: i64,
    resistor: i64,
    iron: i64,
}

async fn post(app: &Router, key: &str, uri: &str, body: Value) -> Value {
    let (status, body) = send(app, "POST", uri, Some(key), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "POST {uri}: {body}");
    body
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap()
}

async fn lab() -> Lab {
    let (app, key) = owner_app().await;
    let p1 = id(&post(
        &app,
        &key,
        "/v1/locations",
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1"}),
    )
    .await);
    let bin = id(&post(
        &app,
        &key,
        "/v1/locations",
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await);
    let project = id(&post(
        &app,
        &key,
        "/v1/locations",
        json!({"code": "LED-MATRIX", "kind": "project", "name": "LED matrix"}),
    )
    .await);
    let resistor = id(&post(&app, &key, "/v1/items",
        json!({"name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity", "measure": "pcs"})).await);
    let iron = id(&post(
        &app,
        &key,
        "/v1/items",
        json!({"name": "Soldering iron Pinecil", "category": "tool", "tracking": "unit"}),
    )
    .await);
    post(
        &app,
        &key,
        "/v1/operations",
        json!({"request_id": "seed", "lines": [{"item_id": resistor, "location_id": bin, "delta": 20}]}),
    )
    .await;
    post(
        &app,
        &key,
        &format!("/v1/items/{iron}/units"),
        json!({"location_id": bin, "label": "IRON-01"}),
    )
    .await;
    Lab {
        app,
        key,
        p1,
        bin,
        project,
        resistor,
        iron,
    }
}

impl Lab {
    async fn delete(&self, what: &str, id: i64) -> (StatusCode, Value) {
        send(
            &self.app,
            "DELETE",
            &format!("/v1/{what}/{id}"),
            Some(&self.key),
            None,
        )
        .await
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        send(&self.app, "GET", uri, Some(&self.key), None).await
    }

    async fn operate(&self, body: Value) -> Value {
        post(&self.app, &self.key, "/v1/operations", body).await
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
}

// ---- items ----

#[tokio::test]
async fn deleting_an_item_removes_it_with_its_stock() {
    let lab = lab().await;
    let (status, body) = lab.delete("items", lab.resistor).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, _) = lab.get(&format!("/v1/items/{}", lab.resistor)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, found) = lab.get("/v1/items?include_archived=true").await;
    assert!(
        found
            .as_array()
            .unwrap()
            .iter()
            .all(|i| id(i) != lab.resistor),
        "{found}"
    );
    let (_, bin) = lab.get(&format!("/v1/locations/{}", lab.bin)).await;
    assert!(
        !bin.to_string().contains("Resistor"),
        "bin still lists it: {bin}"
    );
}

#[tokio::test]
async fn deleting_a_unit_item_removes_its_units() {
    let lab = lab().await;
    let (status, body) = lab.delete("items", lab.iron).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = lab.get(&format!("/v1/items/{}/units", lab.iron)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The bin is now empty except for the resistors, and the label is free again.
    let (_, bin) = lab.get(&format!("/v1/locations/{}", lab.bin)).await;
    assert!(!bin.to_string().contains("IRON-01"), "{bin}");
    let iron = id(&post(
        &lab.app,
        &lab.key,
        "/v1/items",
        json!({"name": "Soldering iron Pinecil", "category": "tool", "tracking": "unit"}),
    )
    .await);
    post(
        &lab.app,
        &lab.key,
        &format!("/v1/items/{iron}/units"),
        json!({"label": "IRON-01"}),
    )
    .await;
}

#[tokio::test]
async fn deleting_an_archived_item_works_and_its_name_can_be_reused() {
    let lab = lab().await;
    let (status, _) = send(
        &lab.app,
        "PATCH",
        &format!("/v1/items/{}", lab.resistor),
        Some(&lab.key),
        Some(json!({"archived": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = lab.delete("items", lab.resistor).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    post(&lab.app, &lab.key, "/v1/items",
        json!({"name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity", "measure": "pcs"})).await;
}

#[tokio::test]
async fn deleting_an_unknown_item_is_404() {
    let lab = lab().await;
    let (status, body) = lab.delete("items", 9999).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body["error"].is_string(), "{body}");
}

#[tokio::test]
async fn other_items_in_the_same_operation_keep_their_history_and_stock() {
    let lab = lab().await;
    let cap = id(&post(&lab.app, &lab.key, "/v1/items",
        json!({"name": "Capacitor 100 nF 50 V 0805", "category": "capacitor", "tracking": "quantity", "measure": "pcs"})).await);
    let both = lab
        .operate(json!({"request_id": "both", "lines": [
            {"item_id": lab.resistor, "location_id": lab.bin, "delta": 5},
            {"item_id": cap, "location_id": lab.bin, "delta": 10}]}))
        .await;

    lab.delete("items", lab.resistor).await;

    let (_, cap_now) = lab.get(&format!("/v1/items/{cap}")).await;
    assert_eq!(cap_now["total"], 10, "{cap_now}");
    let (_, ops) = lab.get("/v1/operations").await;
    let op = ops
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == both["id"])
        .expect("the operation stays: it still has the capacitor line");
    let lines = op["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{op}");
    assert_eq!(lines[0]["item_id"], cap);
}

#[tokio::test]
async fn operations_left_empty_by_a_delete_are_removed() {
    let lab = lab().await;
    let take = lab
        .operate(json!({"request_id": "take", "lines": [
            {"item_id": lab.resistor, "location_id": lab.bin, "delta": -3}]}))
        .await;
    lab.undo(&take, "undo-take").await;

    lab.delete("items", lab.resistor).await;

    let (_, ops) = lab.get("/v1/operations").await;
    let request_ids: Vec<&str> = ops
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["request_id"].as_str().unwrap())
        .collect();
    for gone in ["seed", "take", "undo-take"] {
        assert!(!request_ids.contains(&gone), "{gone} still listed: {ops}");
    }
}

#[tokio::test]
async fn an_operation_that_lost_lines_cant_be_undone() {
    let lab = lab().await;
    let cap = id(&post(&lab.app, &lab.key, "/v1/items",
        json!({"name": "Capacitor 100 nF 50 V 0805", "category": "capacitor", "tracking": "quantity", "measure": "pcs"})).await);
    let both = lab
        .operate(json!({"request_id": "both", "lines": [
            {"item_id": lab.resistor, "location_id": lab.bin, "delta": 5},
            {"item_id": cap, "location_id": lab.bin, "delta": 10}]}))
        .await;
    lab.delete("items", lab.resistor).await;

    let (status, body) = lab.undo(&both, "undo-both").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("deleted"),
        "the message says why: {body}"
    );
    let (_, cap_now) = lab.get(&format!("/v1/items/{cap}")).await;
    assert_eq!(cap_now["total"], 10, "nothing changed");
}

// ---- locations ----

#[tokio::test]
async fn deleting_an_empty_location() {
    let lab = lab().await;
    let (status, body) = lab.delete("locations", lab.project).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = lab.get(&format!("/v1/locations/{}", lab.project)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The code is free again.
    post(
        &lab.app,
        &lab.key,
        "/v1/locations",
        json!({"code": "LED-MATRIX", "kind": "project", "name": "LED matrix v2"}),
    )
    .await;
}

#[tokio::test]
async fn a_location_with_stock_units_or_children_is_409() {
    let lab = lab().await;

    // Shelf P1 has the bin in it.
    let (status, body) = lab.delete("locations", lab.p1).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("P1-001"), "{body}");

    // The bin has resistors and the iron.
    let (status, body) = lab.delete("locations", lab.bin).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // Take the resistors out: the iron unit still blocks it.
    lab.operate(json!({"request_id": "out", "lines": [
        {"item_id": lab.resistor, "location_id": lab.bin, "delta": -20}]}))
        .await;
    let (status, body) = lab.delete("locations", lab.bin).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("unit"), "{body}");

    // Take the iron off the bin (owned, no location): the bin can go, then the shelf.
    let (_, units) = lab.get(&format!("/v1/items/{}/units", lab.iron)).await;
    let unit = units[0]["id"].clone();
    lab.operate(json!({"request_id": "iron-out", "unit_changes": [
        {"unit_id": unit, "location_id": null}]}))
        .await;
    let (status, body) = lab.delete("locations", lab.bin).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = lab.delete("locations", lab.p1).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn a_location_whose_parts_all_left_can_be_deleted_and_moves_through_it_cant_be_undone() {
    let lab = lab().await;
    // Use all 20 resistors in the project, then finish the project.
    let build = lab
        .operate(json!({"request_id": "build", "lines": [
            {"item_id": lab.resistor, "location_id": lab.bin, "delta": -20},
            {"item_id": lab.resistor, "location_id": lab.project, "delta": 20}]}))
        .await;
    lab.operate(json!({"request_id": "done", "lines": [
        {"item_id": lab.resistor, "location_id": lab.project, "delta": -20}]}))
        .await;

    let (status, body) = lab.delete("locations", lab.project).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = lab.undo(&build, "undo-build").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (_, item) = lab.get(&format!("/v1/items/{}", lab.resistor)).await;
    assert_eq!(item["total"], 0, "{item}");
}

#[tokio::test]
async fn deleting_an_unknown_location_is_404() {
    let lab = lab().await;
    let (status, body) = lab.delete("locations", 9999).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ---- permissions ----

#[tokio::test]
async fn a_viewer_cant_delete_and_an_editor_can() {
    let lab = lab().await;
    let (_, viewer) = user_with_role(&lab.app, &lab.key, "viewer").await;
    let (_, editor) = user_with_role(&lab.app, &lab.key, "editor").await;

    for (what, id) in [("items", lab.resistor), ("locations", lab.project)] {
        let uri = format!("/v1/{what}/{id}");
        let (status, _) = send(&lab.app, "DELETE", &uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = send(&lab.app, "DELETE", &uri, Some(&viewer), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "viewer deleting {uri}");
        let (status, body) = send(&lab.app, "DELETE", &uri, Some(&editor), None).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "editor deleting {uri}: {body}"
        );
    }
}

// ---- export ----

#[tokio::test]
async fn export_after_deletes_imports_and_pruned_operations_stay_unundoable() {
    let lab = lab().await;
    let cap = id(&post(&lab.app, &lab.key, "/v1/items",
        json!({"name": "Capacitor 100 nF 50 V 0805", "category": "capacitor", "tracking": "quantity", "measure": "pcs"})).await);
    let both = lab
        .operate(json!({"request_id": "both", "lines": [
            {"item_id": lab.resistor, "location_id": lab.bin, "delta": 5},
            {"item_id": cap, "location_id": lab.bin, "delta": 10}]}))
        .await;
    lab.delete("items", lab.resistor).await;
    lab.delete("locations", lab.project).await;

    let (status, dump) = lab.get("/v1/export").await;
    assert_eq!(status, StatusCode::OK, "{dump}");
    let op = dump["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == both["id"])
        .unwrap();
    assert!(op["pruned_at"].is_string(), "{op}");

    let (new, owner) = owner_app().await;
    let (status, body) = send(&new, "POST", "/v1/import", Some(&owner), Some(dump.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &new,
        "POST",
        &format!("/v1/operations/{}/undo", both["id"]),
        Some(&owner),
        Some(json!({"request_id": "undo-both"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn version_1_files_without_pruned_at_still_import() {
    let lab = lab().await;
    let (_, mut dump) = lab.get("/v1/export").await;
    for op in dump["operations"].as_array_mut().unwrap() {
        op.as_object_mut().unwrap().remove("pruned_at");
    }
    let (new, owner) = owner_app().await;
    let (status, body) = send(&new, "POST", "/v1/import", Some(&owner), Some(dump)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
