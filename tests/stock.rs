//! M4: stock operations and undo.
//! Done when: same request_id changes stock once, taking 99 of 20 is 409,
//! unknown location is 422.

mod common;

use axum::{Router, http::StatusCode};
use common::{create_key, owner_app, send, user_with_role};
use serde_json::{Value, json};

/// Ids of a small lab: shelf P1 with bin P1-001, a project, and two items.
struct Lab {
    app: Router,
    key: String,
    p1: i64,
    bin: i64,
    project: i64,
    resistor: i64,
    alcohol: i64,
}

async fn lab() -> Lab {
    let (app, key) = owner_app().await;
    let post = |uri: &'static str, body: Value| {
        let (app, key) = (app.clone(), key.clone());
        async move {
            let (status, body) = send(&app, "POST", uri, Some(&key), Some(body)).await;
            assert_eq!(status, StatusCode::CREATED, "{uri}: {body}");
            body["id"].as_i64().unwrap()
        }
    };
    let p1 = post(
        "/v1/locations",
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1"}),
    )
    .await;
    let bin = post(
        "/v1/locations",
        json!({"parent_id": p1, "code": "P1-001", "kind": "storage", "name": "Bin 1"}),
    )
    .await;
    let project = post(
        "/v1/locations",
        json!({"code": "LED-MATRIX", "kind": "project", "name": "LED matrix"}),
    )
    .await;
    let resistor = post(
        "/v1/items",
        json!({"name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity",
               "measure": "pcs", "attributes": {"resistance": "10 kΩ", "package": "0805"}}),
    )
    .await;
    let alcohol = post(
        "/v1/items",
        json!({"name": "Isopropyl alcohol", "category": "consumable", "tracking": "level"}),
    )
    .await;
    Lab {
        app,
        key,
        p1,
        bin,
        project,
        resistor,
        alcohol,
    }
}

impl Lab {
    async fn operate(&self, request_id: &str, lines: Value) -> (StatusCode, Value) {
        self.operate_as(&self.key, request_id, lines).await
    }

    async fn operate_as(&self, key: &str, request_id: &str, lines: Value) -> (StatusCode, Value) {
        send(
            &self.app,
            "POST",
            "/v1/operations",
            Some(key),
            Some(json!({"request_id": request_id, "reason": "test", "lines": lines})),
        )
        .await
    }

    /// Adds `qty` of the resistor to the bin.
    async fn add(&self, request_id: &str, qty: i64) -> Value {
        let (status, op) = self
            .operate(
                request_id,
                json!([{"item_id": self.resistor, "location_id": self.bin, "delta": qty}]),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{op}");
        op
    }

    async fn undo(&self, op_id: &Value, request_id: &str) -> (StatusCode, Value) {
        send(
            &self.app,
            "POST",
            &format!("/v1/operations/{op_id}/undo"),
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

    /// The resistor's stock as (location code, quantity) pairs, and its total.
    async fn resistor_stock(&self) -> (Vec<(String, i64)>, i64) {
        let item = self.item(self.resistor).await;
        let lines = item["stock"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                (
                    l["code"].as_str().unwrap().to_string(),
                    l["quantity"].as_i64().unwrap(),
                )
            })
            .collect();
        (lines, item["total"].as_i64().unwrap())
    }
}

fn stock(pairs: &[(&str, i64)]) -> Vec<(String, i64)> {
    pairs.iter().map(|(c, q)| (c.to_string(), *q)).collect()
}

// ---- operations ----

#[tokio::test]
async fn adding_stock_records_an_operation_and_shows_on_the_item() {
    let lab = lab().await;
    let op = lab.add("add-1", 100).await;

    assert!(op["id"].is_i64(), "{op}");
    assert_eq!(op["request_id"], "add-1");
    assert_eq!(op["reason"], "test");
    assert_eq!(op["reverses_id"], Value::Null);
    assert!(op["created_at"].is_string(), "{op}");
    assert_eq!(
        op["lines"],
        json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 100}])
    );

    assert_eq!(lab.resistor_stock().await, (stock(&[("P1-001", 100)]), 100));
    let item = lab.item(lab.resistor).await;
    assert_eq!(item["stock"][0]["kind"], "storage");
    assert_eq!(item["stock"][0]["name"], "Bin 1");
}

#[tokio::test]
async fn a_move_is_two_lines_in_one_operation() {
    let lab = lab().await;
    lab.add("add-1", 100).await;

    let (status, op) = lab
        .operate(
            "move-1",
            json!([
                {"item_id": lab.resistor, "location_id": lab.bin, "delta": -20},
                {"item_id": lab.resistor, "location_id": lab.project, "delta": 20},
            ]),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{op}");

    assert_eq!(
        lab.resistor_stock().await,
        (stock(&[("LED-MATRIX", 20), ("P1-001", 80)]), 100)
    );
    let item = lab.item(lab.resistor).await;
    let project_line = item["stock"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["code"] == "LED-MATRIX")
        .unwrap();
    assert_eq!(project_line["kind"], "project");
}

#[tokio::test]
async fn same_request_id_changes_stock_once() {
    let lab = lab().await;
    let first = lab.add("add-1", 100).await;

    // A retry, e.g. after a dropped connection: same answer, no second change.
    let (status, again) = lab
        .operate(
            "add-1",
            json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 100}]),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["id"], first["id"]);
    assert_eq!(lab.resistor_stock().await.1, 100);
}

#[tokio::test]
async fn same_request_id_with_different_lines_is_409() {
    let lab = lab().await;
    lab.add("add-1", 100).await;
    let (status, body) = lab
        .operate(
            "add-1",
            json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 5}]),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(lab.resistor_stock().await.1, 100);
}

#[tokio::test]
async fn request_ids_are_per_actor() {
    let lab = lab().await;
    lab.add("add-1", 100).await;
    let (_, editor) = user_with_role(&lab.app, &lab.key, "editor").await;
    let (status, body) = lab
        .operate_as(
            &editor,
            "add-1",
            json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 1}]),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(lab.resistor_stock().await.1, 101);
}

#[tokio::test]
async fn taking_99_of_20_is_409() {
    let lab = lab().await;
    lab.add("add-1", 20).await;
    let (status, body) = lab
        .operate(
            "take-1",
            json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": -99}]),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(lab.resistor_stock().await, (stock(&[("P1-001", 20)]), 20));
}

#[tokio::test]
async fn taking_from_a_location_with_none_is_409() {
    let lab = lab().await;
    let (status, body) = lab
        .operate(
            "take-1",
            json!([{"item_id": lab.resistor, "location_id": lab.p1, "delta": -1}]),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn one_bad_line_rolls_back_the_whole_operation() {
    let lab = lab().await;
    lab.add("add-1", 20).await;
    let (status, body) = lab
        .operate(
            "both",
            json!([
                {"item_id": lab.resistor, "location_id": lab.p1, "delta": 50},
                {"item_id": lab.resistor, "location_id": lab.bin, "delta": -99},
            ]),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        lab.resistor_stock().await,
        (stock(&[("P1-001", 20)]), 20),
        "P1 got nothing"
    );

    // The failed request_id wasn't used up.
    let (status, body) = lab
        .operate(
            "both",
            json!([{"item_id": lab.resistor, "location_id": lab.p1, "delta": 50}]),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn unknown_location_is_422() {
    let lab = lab().await;
    let (status, body) = lab
        .operate(
            "x",
            json!([{"item_id": lab.resistor, "location_id": 9999, "delta": 5}]),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn unknown_item_is_422() {
    let lab = lab().await;
    let (status, body) = lab
        .operate(
            "x",
            json!([{"item_id": 9999, "location_id": lab.bin, "delta": 5}]),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn malformed_operations_are_422() {
    let lab = lab().await;
    let zero = json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 0}]);
    let (status, body) = lab.operate("zero", zero).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "zero delta: {body}"
    );

    let (status, body) = lab.operate("empty", json!([])).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "no lines: {body}");

    let (status, body) = lab
        .operate(
            "",
            json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 1}]),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "empty request_id: {body}"
    );

    let (status, body) = send(
        &lab.app,
        "POST",
        "/v1/operations",
        Some(&lab.key),
        Some(json!({"lines": [{"item_id": lab.resistor, "location_id": lab.bin, "delta": 1}]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "missing request_id: {body}"
    );
}

#[tokio::test]
async fn only_quantity_items_move_until_m6() {
    let lab = lab().await;
    let (status, body) = lab
        .operate(
            "x",
            json!([{"item_id": lab.alcohol, "location_id": lab.bin, "delta": 1}]),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn moving_stock_needs_stock_write() {
    let lab = lab().await;
    let line = json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": 1}]);

    let (_, viewer) = user_with_role(&lab.app, &lab.key, "viewer").await;
    let (status, body) = lab.operate_as(&viewer, "v", line.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "viewer: {body}");

    let (_, catalog_only) = create_key(
        &lab.app,
        &lab.key,
        json!({"name": "catalog", "scopes": ["read", "catalog:write"]}),
    )
    .await;
    let (status, body) = lab
        .operate_as(catalog_only["key"].as_str().unwrap(), "c", line)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "catalog:write only: {body}");
}

// ---- undo ----

#[tokio::test]
async fn undo_is_a_new_operation_with_opposite_lines() {
    let lab = lab().await;
    lab.add("add-1", 100).await;
    let (_, mv) = lab
        .operate(
            "move-1",
            json!([
                {"item_id": lab.resistor, "location_id": lab.bin, "delta": -20},
                {"item_id": lab.resistor, "location_id": lab.project, "delta": 20},
            ]),
        )
        .await;

    let (status, undo) = lab.undo(&mv["id"], "undo-1").await;
    assert_eq!(status, StatusCode::CREATED, "{undo}");
    assert_ne!(undo["id"], mv["id"]);
    assert_eq!(undo["reverses_id"], mv["id"]);
    assert_eq!(
        undo["lines"],
        json!([
            {"item_id": lab.resistor, "location_id": lab.bin, "delta": 20},
            {"item_id": lab.resistor, "location_id": lab.project, "delta": -20},
        ])
    );
    assert_eq!(lab.resistor_stock().await, (stock(&[("P1-001", 100)]), 100));
}

#[tokio::test]
async fn undoing_twice_is_409() {
    let lab = lab().await;
    let op = lab.add("add-1", 100).await;
    let (status, _) = lab.undo(&op["id"], "undo-1").await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = lab.undo(&op["id"], "undo-2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(lab.resistor_stock().await.1, 0);
}

#[tokio::test]
async fn undo_retry_with_same_request_id_returns_the_same_undo() {
    let lab = lab().await;
    let op = lab.add("add-1", 100).await;
    let (_, first) = lab.undo(&op["id"], "undo-1").await;
    let (status, again) = lab.undo(&op["id"], "undo-1").await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["id"], first["id"]);
    assert_eq!(lab.resistor_stock().await.1, 0);
}

#[tokio::test]
async fn undo_that_would_go_negative_is_409() {
    let lab = lab().await;
    let add = lab.add("add-1", 10).await;
    let (status, _) = lab
        .operate(
            "take-1",
            json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": -8}]),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    // 8 of the 10 are gone; taking the 10 back out isn't possible.
    let (status, body) = lab.undo(&add["id"], "undo-1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(lab.resistor_stock().await.1, 2);
}

#[tokio::test]
async fn undo_unknown_operation_is_404() {
    let lab = lab().await;
    let (status, body) = lab.undo(&json!(9999), "undo-1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn undo_needs_stock_write() {
    let lab = lab().await;
    let op = lab.add("add-1", 10).await;
    let (_, viewer) = user_with_role(&lab.app, &lab.key, "viewer").await;
    let (status, body) = send(
        &lab.app,
        "POST",
        &format!("/v1/operations/{}/undo", op["id"]),
        Some(&viewer),
        Some(json!({"request_id": "v"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

// ---- history and search ----

#[tokio::test]
async fn operations_are_listed_newest_first_and_filter_by_item() {
    let lab = lab().await;
    lab.add("add-1", 10).await;
    lab.add("add-2", 5).await;

    let (status, list) = send(&lab.app, "GET", "/v1/operations", Some(&lab.key), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let ids: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["request_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["add-2", "add-1"]);
    assert_eq!(list[0]["lines"][0]["delta"], 5);

    let (_, other) = send(
        &lab.app,
        "GET",
        &format!("/v1/operations?item_id={}", lab.alcohol),
        Some(&lab.key),
        None,
    )
    .await;
    assert_eq!(other, json!([]));
}

#[tokio::test]
async fn search_shows_where_things_are_and_how_many() {
    // The v1 question: where are the 10k resistors and how many do I have?
    let lab = lab().await;
    lab.add("add-1", 80).await;
    lab.operate(
        "use",
        json!([{"item_id": lab.resistor, "location_id": lab.project, "delta": 20}]),
    )
    .await;

    let (status, found) = send(&lab.app, "GET", "/v1/items?q=10k", Some(&lab.key), None).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found[0]["total"], 100);
    let lines: Vec<(&str, i64)> = found[0]["stock"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["code"].as_str().unwrap(), l["quantity"].as_i64().unwrap()))
        .collect();
    assert_eq!(lines, [("LED-MATRIX", 20), ("P1-001", 80)]);
}

#[tokio::test]
async fn undoing_an_undo_redoes_it() {
    let lab = lab().await;
    let op = lab.add("add-1", 100).await;
    let (_, undo) = lab.undo(&op["id"], "undo-1").await;
    let (status, redo) = lab.undo(&undo["id"], "redo-1").await;
    assert_eq!(status, StatusCode::CREATED, "{redo}");
    assert_eq!(redo["reverses_id"], undo["id"]);
    assert_eq!(lab.resistor_stock().await.1, 100);
}

#[tokio::test]
async fn history_pages_with_limit_and_before() {
    let lab = lab().await;
    for n in 1..=5 {
        lab.add(&format!("add-{n}"), 1).await;
    }
    let page = |query: &'static str| {
        let lab = &lab;
        async move {
            let (status, list) = send(
                &lab.app,
                "GET",
                &format!("/v1/operations{query}"),
                Some(&lab.key),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{list}");
            list.as_array()
                .unwrap()
                .iter()
                .map(|o| o["request_id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(page("?limit=2").await, ["add-5", "add-4"]);

    let (_, first_page) = send(
        &lab.app,
        "GET",
        "/v1/operations?limit=2",
        Some(&lab.key),
        None,
    )
    .await;
    let oldest_shown = &first_page[1]["id"];
    let (_, next) = send(
        &lab.app,
        "GET",
        &format!("/v1/operations?limit=2&before={oldest_shown}"),
        Some(&lab.key),
        None,
    )
    .await;
    let next: Vec<&str> = next
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["request_id"].as_str().unwrap())
        .collect();
    assert_eq!(next, ["add-3", "add-2"]);

    let (status, _) = send(
        &lab.app,
        "GET",
        "/v1/operations?limit=0",
        Some(&lab.key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

// Several worker threads and eight requests at once, so they really overlap.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_at_once_cannot_spend_the_same_parts() {
    let lab = std::sync::Arc::new(lab().await);
    lab.add("add-1", 20).await;
    // Open enough database connections first; otherwise the first request
    // finishes while the others are still connecting, and nothing overlaps.
    let warm: Vec<_> = (0..8)
        .map(|_| {
            let lab = lab.clone();
            tokio::spawn(async move { lab.item(lab.resistor).await })
        })
        .collect();
    for task in warm {
        task.await.unwrap();
    }
    let tasks: Vec<_> = (0..8)
        .map(|n| {
            let lab = lab.clone();
            tokio::spawn(async move {
                lab.operate(
                    &format!("take-{n}"),
                    json!([{"item_id": lab.resistor, "location_id": lab.bin, "delta": -15}]),
                )
                .await
                .0
            })
        })
        .collect();
    let mut created = 0;
    for task in tasks {
        match task.await.unwrap() {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => {}
            other => panic!("unexpected {other}"),
        }
    }
    assert_eq!(created, 1, "20 in stock covers exactly one take of 15");
    assert_eq!(lab.resistor_stock().await.1, 5);
}
