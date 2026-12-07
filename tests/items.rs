//! M3: items and search.
//! Done when: searching 10k finds the item even with no stock,
//! and 4k7 is refused with "4.7 kΩ" suggested.

mod common;

use axum::{Router, http::StatusCode};
use common::{owner_app, send, user_with_role};
use serde_json::{Value, json};

async fn create(app: &Router, key: &str, body: Value) -> (StatusCode, Value) {
    send(app, "POST", "/v1/items", Some(key), Some(body)).await
}

async fn create_ok(app: &Router, key: &str, body: Value) -> Value {
    let (status, item) = create(app, key, body).await;
    assert_eq!(status, StatusCode::CREATED, "{item}");
    item
}

async fn patch(app: &Router, key: &str, id: &Value, body: Value) -> (StatusCode, Value) {
    send(
        app,
        "PATCH",
        &format!("/v1/items/{id}"),
        Some(key),
        Some(body),
    )
    .await
}

fn resistor(value: &str, package: &str) -> Value {
    json!({
        "name": format!("Resistor {value} {package}"),
        "category": "resistor",
        "tracking": "quantity",
        "measure": "pcs",
        "min_quantity": 20,
        "attributes": {"resistance": value, "package": package, "tolerance": "±1 %"},
    })
}

fn capacitor() -> Value {
    json!({
        "name": "Capacitor 100 nF 50 V 0805",
        "category": "capacitor",
        "tracking": "quantity",
        "measure": "pcs",
        "attributes": {"capacitance": "100 nF", "voltage": "50 V", "package": "0805"},
    })
}

/// A small catalog: four resistors and a capacitor, none with stock.
async fn seed(app: &Router, key: &str) {
    for (value, package) in [
        ("10 kΩ", "0805"),
        ("110 kΩ", "0805"),
        ("1 MΩ", "0805"),
        ("1 mΩ", "1206"),
    ] {
        create_ok(app, key, resistor(value, package)).await;
    }
    create_ok(app, key, capacitor()).await;
}

/// Percent-encodes a query value.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// GET /v1/items with query params; returns the item names, sorted.
async fn search(app: &Router, key: &str, params: &[(&str, &str)]) -> Vec<String> {
    let query: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect();
    let (status, body) = send(
        app,
        "GET",
        &format!("/v1/items?{}", query.join("&")),
        Some(key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{params:?}: {body}");
    let mut names: Vec<String> = body
        .as_array()
        .expect("search returns a JSON array")
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

// ---- create ----

#[tokio::test]
async fn creates_item_with_attributes_and_no_stock() {
    let (app, key) = owner_app().await;
    let item = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;

    assert!(item["id"].is_i64(), "{item}");
    assert_eq!(item["name"], "Resistor 10 kΩ 0805");
    assert_eq!(item["category"], "resistor");
    assert_eq!(item["tracking"], "quantity");
    assert_eq!(item["measure"], "pcs");
    assert_eq!(item["min_quantity"], 20);
    assert_eq!(item["attributes"]["resistance"], "10 kΩ");
    assert_eq!(item["archived_at"], Value::Null);
    assert_eq!(item["total"], 0);
    assert_eq!(item["stock"], json!([]));
}

#[tokio::test]
async fn attributes_default_to_empty_object() {
    let (app, key) = owner_app().await;
    let item = create_ok(
        &app,
        &key,
        json!({"name": "Soldering iron", "category": "tool", "tracking": "unit"}),
    )
    .await;
    assert_eq!(item["attributes"], json!({}));
    assert_eq!(item["measure"], Value::Null);
}

#[tokio::test]
async fn quantity_item_needs_a_measure() {
    let (app, key) = owner_app().await;
    let (status, body) = create(
        &app,
        &key,
        json!({"name": "Nameless", "tracking": "quantity"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn level_item_needs_no_measure() {
    let (app, key) = owner_app().await;
    create_ok(
        &app,
        &key,
        json!({"name": "Isopropyl alcohol", "category": "consumable", "tracking": "level"}),
    )
    .await;
}

#[tokio::test]
async fn marking_code_is_refused_with_standard_form_suggested() {
    let (app, key) = owner_app().await;
    let (status, body) = create(&app, &key, resistor("4k7", "0805")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let error = body["error"].as_str().unwrap_or_default();
    assert!(error.contains("4.7 kΩ"), "{body}");
    assert!(error.contains("resistance"), "says which attribute: {body}");
}

#[tokio::test]
async fn other_non_standard_values_are_refused() {
    let (app, key) = owner_app().await;
    for (attr, value, expected) in [
        ("resistance", "10kΩ", "10 kΩ"),
        ("capacitance", "0.1 µF", "100 nF"),
        ("tolerance", "1%", "1 %"),
        ("power", "0.25 W", "250 mW"),
    ] {
        let (status, body) = create(
            &app,
            &key,
            json!({"name": "x", "tracking": "quantity", "measure": "pcs", "attributes": {attr: value}}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{attr}={value}: {body}"
        );
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains(expected),
            "{body}"
        );
    }
}

#[tokio::test]
async fn lookalike_characters_are_stored_as_standard_ones() {
    let (app, key) = owner_app().await;
    let item = create_ok(
        &app,
        &key,
        json!({"name": "Capacitor 4.7 µF", "tracking": "quantity", "measure": "pcs",
               "attributes": {"capacitance": "4.7 \u{03BC}F"}}),
    )
    .await;
    assert_eq!(item["attributes"]["capacitance"], "4.7 \u{00B5}F");
}

#[tokio::test]
async fn text_attributes_are_stored_as_written() {
    let (app, key) = owner_app().await;
    let item = create_ok(
        &app,
        &key,
        json!({"name": "Screw M3 × 10 ISO 4762", "category": "screw", "tracking": "quantity",
               "measure": "pcs", "attributes": {"thread": "M3", "length": "10 mm",
               "head": "ISO 4762", "material": "A2", "pins": 0}}),
    )
    .await;
    assert_eq!(item["attributes"]["thread"], "M3");
    assert_eq!(item["attributes"]["head"], "ISO 4762");
    assert_eq!(
        item["attributes"]["pins"], 0,
        "numbers are allowed and unchecked"
    );
}

#[tokio::test]
async fn attribute_keys_must_be_lowercase() {
    let (app, key) = owner_app().await;
    let (status, body) = create(
        &app,
        &key,
        json!({"name": "x", "tracking": "unit", "attributes": {"Package": "0805"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn nested_attribute_values_are_refused() {
    let (app, key) = owner_app().await;
    let (status, body) = create(
        &app,
        &key,
        json!({"name": "x", "tracking": "unit", "attributes": {"size": {"w": "1 mm"}}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn category_must_be_lowercase() {
    let (app, key) = owner_app().await;
    let (status, body) = create(
        &app,
        &key,
        json!({"name": "x", "category": "Resistor", "tracking": "unit"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn viewer_cannot_create_items() {
    let (app, owner) = owner_app().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;
    let (status, body) = create(&app, &viewer, resistor("10 kΩ", "0805")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

// ---- get ----

#[tokio::test]
async fn get_returns_item_with_stock() {
    let (app, key) = owner_app().await;
    let created = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    let (status, item) = send(
        &app,
        "GET",
        &format!("/v1/items/{}", created["id"]),
        Some(&key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item, created);
}

#[tokio::test]
async fn get_unknown_item_is_404() {
    let (app, key) = owner_app().await;
    let (status, body) = send(&app, "GET", "/v1/items/9999", Some(&key), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ---- patch ----

#[tokio::test]
async fn patch_merges_attributes_and_null_removes_one() {
    let (app, key) = owner_app().await;
    let item = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;

    let (status, body) = patch(
        &app,
        &key,
        &item["id"],
        json!({"name": "Resistor 10 kΩ 0805 thin film",
               "attributes": {"power": "125 mW", "tolerance": null}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Resistor 10 kΩ 0805 thin film");
    assert_eq!(
        body["attributes"],
        json!({"resistance": "10 kΩ", "package": "0805", "power": "125 mW"})
    );
}

#[tokio::test]
async fn patch_checks_values_too() {
    let (app, key) = owner_app().await;
    let item = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    let (status, body) = patch(
        &app,
        &key,
        &item["id"],
        json!({"attributes": {"power": "0.125W"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("125 mW"),
        "{body}"
    );
}

#[tokio::test]
async fn patch_clears_nullable_fields() {
    let (app, key) = owner_app().await;
    let item = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    let (status, body) = patch(
        &app,
        &key,
        &item["id"],
        json!({"min_quantity": null, "category": null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["min_quantity"], Value::Null);
    assert_eq!(body["category"], Value::Null);
}

#[tokio::test]
async fn tracking_cannot_be_changed() {
    let (app, key) = owner_app().await;
    let item = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    let (status, body) = patch(&app, &key, &item["id"], json!({"tracking": "unit"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn archived_items_are_hidden_from_search_unless_asked() {
    let (app, key) = owner_app().await;
    let item = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;

    let (status, body) = patch(&app, &key, &item["id"], json!({"archived": true})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["archived_at"].is_string(), "{body}");

    assert!(search(&app, &key, &[("q", "10k")]).await.is_empty());
    assert_eq!(
        search(&app, &key, &[("q", "10k"), ("include_archived", "true")]).await,
        ["Resistor 10 kΩ 0805"]
    );

    let (status, body) = patch(&app, &key, &item["id"], json!({"archived": false})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["archived_at"], Value::Null);
    assert_eq!(
        search(&app, &key, &[("q", "10k")]).await,
        ["Resistor 10 kΩ 0805"]
    );
}

#[tokio::test]
async fn patch_unknown_item_is_404() {
    let (app, key) = owner_app().await;
    let (status, body) = patch(&app, &key, &json!(9999), json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ---- search ----

#[tokio::test]
async fn searching_10k_finds_the_item_even_with_no_stock() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;

    let (status, body) = send(&app, "GET", "/v1/items?q=10k", Some(&key), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let found = body.as_array().unwrap();
    assert_eq!(found.len(), 1, "only 10 kΩ, not 110 kΩ: {body}");
    assert_eq!(found[0]["name"], "Resistor 10 kΩ 0805");
    assert_eq!(found[0]["total"], 0);
    assert_eq!(found[0]["stock"], json!([]));
}

#[tokio::test]
async fn loose_ways_of_writing_a_value_all_find_it() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;
    for q in ["10k", "10K", "10kohm", "10kΩ", "10 kΩ", "10 k"] {
        assert_eq!(
            search(&app, &key, &[("q", q)]).await,
            ["Resistor 10 kΩ 0805"],
            "q={q}"
        );
    }
    for q in ["100n", "100nF", "0.1u", "0.1uF", "100 nF"] {
        assert_eq!(
            search(&app, &key, &[("q", q)]).await,
            ["Capacitor 100 nF 50 V 0805"],
            "q={q}"
        );
    }
}

#[tokio::test]
async fn prefix_case_matters_in_search() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;
    assert_eq!(
        search(&app, &key, &[("q", "1M")]).await,
        ["Resistor 1 MΩ 0805"]
    );
    assert_eq!(
        search(&app, &key, &[("q", "1m")]).await,
        ["Resistor 1 mΩ 1206"]
    );
}

#[tokio::test]
async fn all_words_must_match_and_plurals_are_fine() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;
    assert_eq!(
        search(&app, &key, &[("q", "10k resistors")]).await,
        ["Resistor 10 kΩ 0805"]
    );
    assert!(
        search(&app, &key, &[("q", "10k capacitor")])
            .await
            .is_empty()
    );
    assert_eq!(
        search(&app, &key, &[("q", "50V")]).await,
        ["Capacitor 100 nF 50 V 0805"]
    );
}

#[tokio::test]
async fn text_search_ignores_case() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;
    assert_eq!(
        search(&app, &key, &[("q", "CAPACITOR")]).await,
        ["Capacitor 100 nF 50 V 0805"]
    );
}

#[tokio::test]
async fn filter_by_category_and_attribute() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;

    assert_eq!(
        search(&app, &key, &[("category", "capacitor")]).await,
        ["Capacitor 100 nF 50 V 0805"]
    );
    assert_eq!(
        search(&app, &key, &[("attr.package", "1206")]).await,
        ["Resistor 1 mΩ 1206"]
    );
    assert_eq!(
        search(
            &app,
            &key,
            &[("category", "resistor"), ("attr.resistance", "10k")]
        )
        .await,
        ["Resistor 10 kΩ 0805"]
    );
    assert_eq!(
        search(&app, &key, &[]).await.len(),
        5,
        "no filters lists everything"
    );
}

#[tokio::test]
async fn sql_wildcards_in_search_are_literal() {
    let (app, key) = owner_app().await;
    seed(&app, &key).await;
    assert!(search(&app, &key, &[("q", "_")]).await.is_empty());
}

#[tokio::test]
async fn viewer_can_search_but_needs_a_key() {
    let (app, owner) = owner_app().await;
    seed(&app, &owner).await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;
    assert_eq!(
        search(&app, &viewer, &[("q", "10k")]).await,
        ["Resistor 10 kΩ 0805"]
    );

    let (status, _) = send(&app, "GET", "/v1/items?q=10k", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// ---- unique names (one active item per name) ----

#[tokio::test]
async fn duplicate_active_name_is_409_ignoring_case() {
    let (app, key) = owner_app().await;
    create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    let mut again = resistor("10 kΩ", "0805");
    again["name"] = json!("resistor 10 KΩ 0805");
    let (status, body) = create(&app, &key, again).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("already"),
        "{body}"
    );
}

#[tokio::test]
async fn an_archived_name_can_be_used_again_but_not_unarchived_into_a_clash() {
    let (app, key) = owner_app().await;
    let old = create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    patch(&app, &key, &old["id"], json!({"archived": true})).await;
    create_ok(&app, &key, resistor("10 kΩ", "0805")).await;

    let (status, body) = patch(&app, &key, &old["id"], json!({"archived": false})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn renaming_onto_an_existing_name_is_409() {
    let (app, key) = owner_app().await;
    create_ok(&app, &key, resistor("10 kΩ", "0805")).await;
    let other = create_ok(&app, &key, resistor("4.7 kΩ", "0805")).await;
    let (status, body) = patch(
        &app,
        &key,
        &other["id"],
        json!({"name": "Resistor 10 kΩ 0805"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}
