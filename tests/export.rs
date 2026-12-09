//! M8 / v1.0: GET /v1/export writes the whole inventory with its history; POST /v1/import
//! restores it on an empty server.
//! Done when: I can rebuild my inventory on an empty server from the README and an export.

mod common;

use axum::{Router, http::StatusCode};
use common::{OWNER_EMAIL, owner_app, send, user_with_role};
use serde_json::{Value, json};

async fn ok(app: &Router, key: &str, method: &str, uri: &str, body: Value) -> Value {
    let (status, body) = send(app, method, uri, Some(key), Some(body)).await;
    assert!(
        status.is_success(),
        "{method} {uri} answered {status}: {body}"
    );
    body
}

async fn get(app: &Router, key: &str, uri: &str) -> Value {
    let (status, body) = send(app, "GET", uri, Some(key), None).await;
    assert_eq!(status, StatusCode::OK, "GET {uri}: {body}");
    body
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap()
}

/// A lab with something of everything: nested locations, a project, quantity, level and
/// unit items, units, moves, a level change, a unit change, an undo, an archived item,
/// an editor who did one move, and a disabled viewer.
async fn lab() -> (Router, String) {
    let (app, owner) = owner_app().await;
    let (_, editor) = user_with_role(&app, &owner, "editor").await;
    let (viewer_id, _) = user_with_role(&app, &owner, "viewer").await;
    ok(
        &app,
        &owner,
        "PATCH",
        &format!("/v1/users/{viewer_id}"),
        json!({"disabled": true}),
    )
    .await;

    let p1 = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/locations",
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1", "description": "Left wall"}),
    )
    .await);
    let bin = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/locations",
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await);
    let project = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/locations",
        json!({"code": "LED-MATRIX", "kind": "project", "name": "LED matrix"}),
    )
    .await);

    let resistor = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/items",
        json!({
        "name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity",
        "measure": "pcs", "min_quantity": 20,
        "attributes": {"resistance": "10 kΩ", "package": "0805"}}),
    )
    .await);
    let alcohol = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/items",
        json!({"name": "Isopropyl alcohol", "category": "consumable", "tracking": "level"}),
    )
    .await);
    let pla = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/items",
        json!({
        "name": "PLA black 1 kg", "category": "filament", "tracking": "unit", "measure": "g",
        "attributes": {"material": "PLA", "colour": "black", "weight": "1 kg"}}),
    )
    .await);
    let old = id(&ok(
        &app,
        &owner,
        "POST",
        "/v1/items",
        json!({"name": "Old thing", "tracking": "quantity", "measure": "pcs"}),
    )
    .await);
    ok(
        &app,
        &owner,
        "PATCH",
        &format!("/v1/items/{old}"),
        json!({"archived": true}),
    )
    .await;

    let roll = id(&ok(
        &app,
        &owner,
        "POST",
        &format!("/v1/items/{pla}/units"),
        json!({"label": "PLA-1", "location_id": bin, "remaining": 1000}),
    )
    .await);

    ok(
        &app,
        &owner,
        "POST",
        "/v1/operations",
        json!({"request_id": "stock-in", "reason": "order",
        "lines": [{"item_id": resistor, "location_id": bin, "delta": 100}]}),
    )
    .await;
    ok(
        &app,
        &editor,
        "POST",
        "/v1/operations",
        json!({"request_id": "build", "reason": "LED matrix build",
        "lines": [{"item_id": resistor, "location_id": bin, "delta": -20},
                  {"item_id": resistor, "location_id": project, "delta": 20}]}),
    )
    .await;
    ok(
        &app,
        &owner,
        "POST",
        "/v1/operations",
        json!({"request_id": "level",
        "lines": [{"item_id": alcohol, "location_id": p1, "delta": 2}]}),
    )
    .await;
    let print = ok(
        &app,
        &owner,
        "POST",
        "/v1/operations",
        json!({"request_id": "print",
        "unit_changes": [{"unit_id": roll, "remaining": 750}]}),
    )
    .await;
    let mistake = ok(
        &app,
        &owner,
        "POST",
        "/v1/operations",
        json!({"request_id": "oops",
        "lines": [{"item_id": resistor, "location_id": bin, "delta": -5}]}),
    )
    .await;
    ok(
        &app,
        &owner,
        "POST",
        &format!("/v1/operations/{}/undo", id(&mistake)),
        json!({"request_id": "undo-oops"}),
    )
    .await;
    let _ = print;
    (app, owner)
}

async fn export(app: &Router, key: &str) -> Value {
    get(app, key, "/v1/export").await
}

#[tokio::test]
async fn export_contains_everything_but_secrets() {
    let (app, owner) = lab().await;
    let dump = export(&app, &owner).await;

    assert_eq!(dump["format"], "labstash");
    assert_eq!(dump["version"], 1);
    assert_eq!(dump["server_version"], env!("CARGO_PKG_VERSION"));
    assert!(dump["exported_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(dump["actors"].as_array().unwrap().len(), 3);
    assert_eq!(dump["locations"].as_array().unwrap().len(), 3);
    assert_eq!(dump["items"].as_array().unwrap().len(), 4);
    assert_eq!(dump["units"].as_array().unwrap().len(), 1);
    assert_eq!(dump["operations"].as_array().unwrap().len(), 6);

    let bin_stock: Vec<&Value> = dump["stock"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["quantity"] == 80)
        .collect();
    assert_eq!(
        bin_stock.len(),
        1,
        "resistors in the bin: {}",
        dump["stock"]
    );

    let build = dump["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["request_id"] == "build")
        .unwrap();
    assert_eq!(build["lines"].as_array().unwrap().len(), 2);
    let print = dump["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["request_id"] == "print")
        .unwrap();
    assert_eq!(print["unit_changes"][0]["from_remaining"], 1000);
    assert_eq!(print["unit_changes"][0]["to_remaining"], 750);

    let text = dump.to_string();
    assert!(!text.contains("password"), "no passwords or hashes");
    assert!(!text.contains("inv_"), "no keys");
    assert!(!text.contains("key_hash"));
}

#[tokio::test]
async fn round_trip_rebuilds_the_inventory_on_an_empty_server() {
    let (old, old_owner) = lab().await;
    let dump = export(&old, &old_owner).await;

    let (new, new_owner) = owner_app().await;
    let (status, summary) = send(
        &new,
        "POST",
        "/v1/import",
        Some(&new_owner),
        Some(dump.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{summary}");
    assert_eq!(summary["locations"], 3);
    assert_eq!(summary["items"], 4);
    assert_eq!(summary["units"], 1);
    assert_eq!(summary["operations"], 6);

    // Same ids, same contents, same totals and free counts.
    for uri in [
        "/v1/locations",
        "/v1/items?include_archived=true",
        "/v1/shopping-list",
    ] {
        assert_eq!(
            get(&old, &old_owner, uri).await,
            get(&new, &new_owner, uri).await,
            "{uri}"
        );
    }
    let p1 = dump["locations"][0]["id"].as_i64().unwrap();
    let uri = format!("/v1/locations/{p1}");
    assert_eq!(
        get(&old, &old_owner, &uri).await,
        get(&new, &new_owner, &uri).await
    );

    // History comes along, with each operation still credited to its person.
    let strip = |ops: Value| -> Vec<Value> {
        ops.as_array()
            .unwrap()
            .iter()
            .map(|o| {
                let mut o = o.clone();
                o.as_object_mut().unwrap().remove("actor_id");
                o
            })
            .collect()
    };
    let old_ops = get(&old, &old_owner, "/v1/operations").await;
    let new_ops = get(&new, &new_owner, "/v1/operations").await;
    assert_eq!(strip(old_ops), strip(new_ops.clone()));
    let users = get(&new, &new_owner, "/v1/users").await;
    let editor_id = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["email"] == "editor@example.com")
        .unwrap()["id"]
        .clone();
    let build = new_ops
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["request_id"] == "build")
        .unwrap();
    assert_eq!(build["actor_id"], editor_id);
}

#[tokio::test]
async fn restored_history_can_be_undone_and_new_ids_follow_on() {
    let (old, old_owner) = lab().await;
    let dump = export(&old, &old_owner).await;
    let (new, owner) = owner_app().await;
    ok(&new, &owner, "POST", "/v1/import", dump.clone()).await;

    let build_id = dump["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["request_id"] == "build")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let undo = ok(
        &new,
        &owner,
        "POST",
        &format!("/v1/operations/{build_id}/undo"),
        json!({"request_id": "undo-build"}),
    )
    .await;
    assert_eq!(undo["reverses_id"], build_id);

    let max_item = dump["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(id)
        .max()
        .unwrap();
    let item = ok(&new, &owner, "POST", "/v1/items",
        json!({"name": "Capacitor 100 nF 50 V 0805", "category": "capacitor", "tracking": "quantity", "measure": "pcs"}))
        .await;
    assert!(
        id(&item) > max_item,
        "new ids continue after the imported ones"
    );
    let max_op = dump["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(id)
        .max()
        .unwrap();
    assert!(id(&undo) > max_op);
}

#[tokio::test]
async fn the_owner_is_matched_by_email_and_everyone_else_comes_back_disabled() {
    let (old, old_owner) = lab().await;
    let dump = export(&old, &old_owner).await;
    let (new, owner) = owner_app().await;
    let summary = ok(&new, &owner, "POST", "/v1/import", dump).await;

    let users = get(&new, &owner, "/v1/users").await;
    let users = users.as_array().unwrap();
    assert_eq!(users.len(), 3, "the owner isn't duplicated: {users:?}");
    let by_email = |email: &str| users.iter().find(|u| u["email"] == email).unwrap().clone();
    assert!(by_email(OWNER_EMAIL)["disabled_at"].is_null());
    let editor = by_email("editor@example.com");
    assert_eq!(editor["role"], "editor");
    assert!(
        editor["disabled_at"].is_string(),
        "no password yet, so disabled"
    );
    assert!(by_email("viewer@example.com")["disabled_at"].is_string());
    let listed: Vec<&Value> = summary["disabled_actors"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(listed.len(), 2, "{summary}");

    // The owner gives the editor a password and turns them back on.
    let (status, _) = send(
        &new,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": "editor@example.com", "password": "editor-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    ok(
        &new,
        &owner,
        "PATCH",
        &format!("/v1/users/{}", editor["id"]),
        json!({"password": "fresh-password", "disabled": false}),
    )
    .await;
    let (status, _) = send(
        &new,
        "POST",
        "/v1/login",
        None,
        Some(json!({"email": "editor@example.com", "password": "fresh-password"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn import_refuses_a_server_that_has_inventory() {
    let (old, old_owner) = lab().await;
    let dump = export(&old, &old_owner).await;
    let (status, body) = send(&old, "POST", "/v1/import", Some(&old_owner), Some(dump)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn import_and_export_need_admin() {
    let (old, old_owner) = lab().await;
    let dump = export(&old, &old_owner).await;
    let (status, _) = send(&old, "GET", "/v1/export", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (new, owner) = owner_app().await;
    let (_, editor) = user_with_role(&new, &owner, "editor").await;
    let (status, _) = send(&new, "GET", "/v1/export", Some(&editor), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&new, "POST", "/v1/import", Some(&editor), Some(dump)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// Imports a changed export into a fresh server. Expects 422 and an empty server after.
async fn refused(change: impl FnOnce(&mut Value)) -> String {
    let (old, old_owner) = lab().await;
    let mut dump = export(&old, &old_owner).await;
    change(&mut dump);
    let (new, owner) = owner_app().await;
    let (status, body) = send(&new, "POST", "/v1/import", Some(&owner), Some(dump)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        get(&new, &owner, "/v1/locations").await,
        json!([]),
        "nothing half-imported"
    );
    assert_eq!(
        get(&new, &owner, "/v1/users")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    body["error"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn import_refuses_other_files() {
    let msg = refused(|d| d["format"] = json!("something-else")).await;
    assert!(msg.contains("format"), "{msg}");
    let msg = refused(|d| d["version"] = json!(2)).await;
    assert!(msg.contains("version"), "{msg}");
}

#[tokio::test]
async fn import_refuses_stock_that_history_doesnt_explain() {
    let msg = refused(|d| {
        let stock = d["stock"].as_array_mut().unwrap();
        let line = stock.iter_mut().find(|s| s["quantity"] == 80).unwrap();
        line["quantity"] = json!(85);
    })
    .await;
    assert!(msg.contains("stock"), "{msg}");
}

#[tokio::test]
async fn import_refuses_dangling_references() {
    let msg = refused(|d| d["units"][0]["item_id"] = json!(9999)).await;
    assert!(msg.contains("9999"), "{msg}");
    let msg = refused(|d| d["operations"][1]["actor_id"] = json!(9999)).await;
    assert!(msg.contains("9999"), "{msg}");
}

#[tokio::test]
async fn import_refuses_location_cycles() {
    let msg = refused(|d| {
        let p1 = d["locations"][0]["id"].clone();
        let bin = d["locations"][1]["id"].clone();
        d["locations"][0]["parent_id"] = bin;
        assert_eq!(d["locations"][1]["parent_id"], p1);
    })
    .await;
    assert!(msg.contains("P1"), "{msg}");
}

#[tokio::test]
async fn import_checks_values_like_any_write() {
    let msg = refused(|d| d["items"][0]["attributes"]["resistance"] = json!("10k")).await;
    assert!(msg.contains("resistance"), "{msg}");
}

#[tokio::test]
async fn large_exports_are_accepted() {
    // axum refuses bodies over 2 MB by default; an export may be bigger.
    let (old, old_owner) = lab().await;
    let mut dump = export(&old, &old_owner).await;
    dump["items"][0]["description"] = json!("x".repeat(3 * 1024 * 1024));
    let (new, owner) = owner_app().await;
    let (status, body) = send(&new, "POST", "/v1/import", Some(&owner), Some(dump)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
