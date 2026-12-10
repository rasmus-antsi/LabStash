//! M5: MCP over Streamable HTTP at POST /mcp.
//! Done when: Claude on my phone finds the 10k resistors and the count.
//! These tests check the server side of that: the same calls Claude makes.

mod common;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use common::{create_key, owner_app, send, test_app_with, user_with_role};
use serde_json::{Value, json};
use tower::ServiceExt;

const PROTOCOL: &str = "2026-07-28";

/// One POST to /mcp. Returns the HTTP status and the JSON-RPC message
/// (parsed from JSON or from the last `data:` line of an event stream).
async fn post_mcp(
    app: &Router,
    key: Option<&str>,
    host: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", host)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(key) = key {
        builder = builder.header("authorization", format!("Bearer {key}"));
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let message = serde_json::from_str(&text).unwrap_or_else(|_| {
        text.lines()
            .rev()
            .filter_map(|l| l.strip_prefix("data:"))
            .find_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .unwrap_or(Value::String(text.clone()))
    });
    (status, message)
}

fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": PROTOCOL,
        "io.modelcontextprotocol/clientInfo": {"name": "labstash-tests", "version": "1.0"},
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

/// A JSON-RPC request in the current (stateless) protocol.
async fn rpc(
    app: &Router,
    key: Option<&str>,
    method: &str,
    name: Option<&str>,
    mut params: Value,
) -> (StatusCode, Value) {
    params["_meta"] = meta();
    let mut headers = vec![("mcp-protocol-version", PROTOCOL), ("mcp-method", method)];
    if let Some(name) = name {
        headers.push(("mcp-name", name));
    }
    post_mcp(
        app,
        key,
        "localhost",
        &headers,
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
    )
    .await
}

/// What a tool call returned.
struct ToolResult {
    is_error: bool,
    text: String,
}

impl ToolResult {
    /// The text content as JSON (tools answer with JSON text).
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.text))
    }
}

async fn call(app: &Router, key: &str, tool: &str, arguments: Value) -> ToolResult {
    let (status, message) = rpc(
        app,
        Some(key),
        "tools/call",
        Some(tool),
        json!({"name": tool, "arguments": arguments}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tool}: {message}");
    let result = &message["result"];
    assert!(result.is_object(), "{tool}: no result in {message}");
    ToolResult {
        is_error: result["isError"].as_bool().unwrap_or(false),
        text: result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    }
}

async fn call_ok(app: &Router, key: &str, tool: &str, arguments: Value) -> Value {
    let result = call(app, key, tool, arguments).await;
    assert!(!result.is_error, "{tool} failed: {}", result.text);
    result.json()
}

/// A lab with a bin holding 20 resistors, set up through the REST API.
async fn stocked_lab() -> (Router, String, i64, i64) {
    let (app, key) = owner_app().await;
    let (_, bin) = send(
        &app,
        "POST",
        "/v1/locations",
        Some(&key),
        Some(json!({"code": "P1-001", "kind": "storage", "name": "Bin 1"})),
    )
    .await;
    let (_, item) = send(
        &app,
        "POST",
        "/v1/items",
        Some(&key),
        Some(
            json!({"name": "Resistor 10 kΩ 0805", "category": "resistor", "tracking": "quantity",
                    "measure": "pcs", "attributes": {"resistance": "10 kΩ", "package": "0805"}}),
        ),
    )
    .await;
    let (status, body) = send(&app, "POST", "/v1/operations", Some(&key),
        Some(json!({"request_id": "seed", "lines": [{"item_id": item["id"], "location_id": bin["id"], "delta": 20}]}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (
        app,
        key,
        item["id"].as_i64().unwrap(),
        bin["id"].as_i64().unwrap(),
    )
}

// ---- transport and auth ----

#[tokio::test]
async fn mcp_needs_a_key() {
    let (app, _) = owner_app().await;
    let (status, _) = rpc(&app, None, "tools/list", None, json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mcp_refuses_a_revoked_key() {
    let (app, owner) = owner_app().await;
    let (_, created) = create_key(&app, &owner, json!({"name": "phone", "scopes": ["read"]})).await;
    send(
        &app,
        "DELETE",
        &format!("/v1/keys/{}", created["id"]),
        Some(&owner),
        None,
    )
    .await;
    let (status, _) = rpc(&app, created["key"].as_str(), "tools/list", None, json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn only_localhost_unless_public_host_is_set() {
    let (app, key) = owner_app().await;
    let list =
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": meta()}});
    let headers = [
        ("mcp-protocol-version", PROTOCOL),
        ("mcp-method", "tools/list"),
    ];

    let (status, _) = post_mcp(
        &app,
        Some(&key),
        "labstash.example.com",
        &headers,
        list.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "unknown host");

    let app = test_app_with(labstash::Config {
        bootstrap_token: Some(common::BOOTSTRAP.into()),
        public_host: Some("labstash.example.com".into()),
        ..Default::default()
    })
    .await;
    let key = common::setup_owner(&app).await;
    let (status, message) =
        post_mcp(&app, Some(&key), "labstash.example.com", &headers, list).await;
    assert_eq!(status, StatusCode::OK, "{message}");
}

#[tokio::test]
async fn older_clients_can_initialize() {
    let (app, key) = owner_app().await;
    let (status, message) = post_mcp(
        &app,
        Some(&key),
        "localhost",
        &[],
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "older-client", "version": "1.0"}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    assert!(
        message["result"]["capabilities"]["tools"].is_object(),
        "{message}"
    );
    assert_eq!(message["result"]["serverInfo"]["name"], "labstash");
    let instructions = message["result"]["instructions"]
        .as_str()
        .unwrap_or_default();
    assert!(
        instructions.contains("10 kΩ"),
        "instructions teach the conventions: {instructions}"
    );

    // Without sessions, the next request stands alone.
    let (status, message) = post_mcp(
        &app,
        Some(&key),
        "localhost",
        &[("mcp-protocol-version", "2025-06-18")],
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    assert!(message["result"]["tools"].is_array(), "{message}");
}

#[tokio::test]
async fn tools_are_the_known_set() {
    let (app, key) = owner_app().await;
    let (status, message) = rpc(&app, Some(&key), "tools/list", None, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{message}");
    let mut names: Vec<&str> = message["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "add_unit",
            "archive_item",
            "create_item",
            "create_location",
            "delete_item",
            "delete_location",
            "get_item",
            "get_location",
            "list_locations",
            "move_stock",
            "search_items",
            "set_level",
            "shopping_list",
            "undo_operation",
            "update_location",
            "update_unit"
        ]
    );
    for tool in message["result"]["tools"].as_array().unwrap() {
        assert!(
            tool["description"].as_str().is_some_and(|d| d.len() > 20),
            "{tool}"
        );
        assert!(tool["inputSchema"].is_object(), "{tool}");
    }
}

// ---- reading ----

#[tokio::test]
async fn search_answers_where_the_10k_resistors_are_and_how_many() {
    let (app, key, _, _) = stocked_lab().await;
    let found = call_ok(
        &app,
        &key,
        "search_items",
        json!({"query": "10k resistors"}),
    )
    .await;
    let items = found.as_array().expect("a list of items");
    assert_eq!(items.len(), 1, "{found}");
    assert_eq!(items[0]["name"], "Resistor 10 kΩ 0805");
    assert_eq!(items[0]["total"], 20);
    assert_eq!(items[0]["stock"][0]["code"], "P1-001");
    assert_eq!(items[0]["stock"][0]["quantity"], 20);
}

#[tokio::test]
async fn search_filters_by_category() {
    let (app, key, _, _) = stocked_lab().await;
    let found = call_ok(&app, &key, "search_items", json!({"category": "capacitor"})).await;
    assert_eq!(found, json!([]));
    let found = call_ok(&app, &key, "search_items", json!({"category": "resistor"})).await;
    assert_eq!(found.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn get_item_and_list_locations() {
    let (app, key, item, _) = stocked_lab().await;
    let got = call_ok(&app, &key, "get_item", json!({"item_id": item})).await;
    assert_eq!(got["total"], 20);

    let missing = call(&app, &key, "get_item", json!({"item_id": 9999})).await;
    assert!(missing.is_error, "{}", missing.text);

    let locations = call_ok(&app, &key, "list_locations", json!({})).await;
    assert_eq!(locations[0]["code"], "P1-001");
}

// ---- writing ----

#[tokio::test]
async fn create_item_explains_how_to_fix_a_value() {
    let (app, key) = owner_app().await;
    let item = json!({"name": "Resistor 4.7 kΩ 0805", "category": "resistor", "tracking": "quantity",
                      "measure": "pcs", "attributes": {"resistance": "4k7", "package": "0805"}});
    let refused = call(&app, &key, "create_item", item.clone()).await;
    assert!(refused.is_error);
    assert!(
        refused.text.contains("4.7 kΩ"),
        "Claude can read the fix: {}",
        refused.text
    );

    let mut fixed = item;
    fixed["attributes"]["resistance"] = json!("4.7 kΩ");
    let created = call_ok(&app, &key, "create_item", fixed).await;
    assert_eq!(created["attributes"]["resistance"], "4.7 kΩ");
}

#[tokio::test]
async fn create_location() {
    let (app, key) = owner_app().await;
    let p1 = call_ok(
        &app,
        &key,
        "create_location",
        json!({"code": "P1", "kind": "storage", "name": "Shelf 1"}),
    )
    .await;
    let bin = call_ok(
        &app,
        &key,
        "create_location",
        json!({"code": "P1-001", "kind": "storage", "name": "Bin 1", "parent_id": p1["id"]}),
    )
    .await;
    assert_eq!(bin["parent_id"], p1["id"]);
}

#[tokio::test]
async fn move_stock_adds_takes_and_moves() {
    let (app, key, item, bin) = stocked_lab().await;
    let project = call_ok(
        &app,
        &key,
        "create_location",
        json!({"code": "LED-MATRIX", "kind": "project", "name": "LED matrix"}),
    )
    .await;

    // Move 5 from the bin to the project.
    let op = call_ok(
        &app,
        &key,
        "move_stock",
        json!({
        "request_id": "m1", "item_id": item, "quantity": 5,
        "from_location_id": bin, "to_location_id": project["id"], "reason": "LED matrix build"}),
    )
    .await;
    assert_eq!(op["lines"].as_array().unwrap().len(), 2);

    // Take 3 out (used up), add 10 (bought).
    call_ok(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "m2", "item_id": item, "quantity": 3, "from_location_id": bin}),
    )
    .await;
    call_ok(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "m3", "item_id": item, "quantity": 10, "to_location_id": bin}),
    )
    .await;

    let got = call_ok(&app, &key, "get_item", json!({"item_id": item})).await;
    assert_eq!(got["total"], 20 - 3 + 10);
}

#[tokio::test]
async fn move_stock_retry_changes_stock_once() {
    let (app, key, item, bin) = stocked_lab().await;
    let args =
        json!({"request_id": "take-1", "item_id": item, "quantity": 5, "from_location_id": bin});
    let first = call_ok(&app, &key, "move_stock", args.clone()).await;
    let again = call_ok(&app, &key, "move_stock", args).await;
    assert_eq!(again["id"], first["id"]);
    assert_eq!(
        call_ok(&app, &key, "get_item", json!({"item_id": item})).await["total"],
        15
    );
}

#[tokio::test]
async fn move_stock_explains_problems() {
    let (app, key, item, bin) = stocked_lab().await;
    let too_many = call(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "x", "item_id": item, "quantity": 99, "from_location_id": bin}),
    )
    .await;
    assert!(too_many.is_error);
    assert!(too_many.text.contains("not enough"), "{}", too_many.text);

    let nowhere = call(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "y", "item_id": item, "quantity": 1}),
    )
    .await;
    assert!(nowhere.is_error, "needs from or to: {}", nowhere.text);

    let zero = call(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "z", "item_id": item, "quantity": 0, "to_location_id": bin}),
    )
    .await;
    assert!(zero.is_error, "{}", zero.text);
}

#[tokio::test]
async fn undo_operation() {
    let (app, key, item, bin) = stocked_lab().await;
    let op = call_ok(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "t", "item_id": item, "quantity": 5, "from_location_id": bin}),
    )
    .await;
    let undo = call_ok(
        &app,
        &key,
        "undo_operation",
        json!({"request_id": "u", "operation_id": op["id"]}),
    )
    .await;
    assert_eq!(undo["reverses_id"], op["id"]);
    assert_eq!(
        call_ok(&app, &key, "get_item", json!({"item_id": item})).await["total"],
        20
    );
}

// ---- permissions ----

#[tokio::test]
async fn viewer_can_search_but_not_write() {
    let (app, owner, item, bin) = stocked_lab().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;

    call_ok(&app, &viewer, "search_items", json!({"query": "10k"})).await;
    let refused = call(
        &app,
        &viewer,
        "move_stock",
        json!({"request_id": "v", "item_id": item, "quantity": 1, "from_location_id": bin}),
    )
    .await;
    assert!(refused.is_error);
    assert!(refused.text.contains("not allowed"), "{}", refused.text);
}

#[tokio::test]
async fn claude_as_an_agent_actor_can_edit_but_its_writes_are_its_own() {
    let (app, owner, item, bin) = stocked_lab().await;
    let (_, agent) = send(
        &app,
        "POST",
        "/v1/users",
        Some(&owner),
        Some(json!({"kind": "agent", "name": "Claude", "role": "editor"})),
    )
    .await;
    let (_, created) = create_key(
        &app,
        &owner,
        json!({"name": "claude-connector", "actor_id": agent["id"],
        "scopes": ["read", "stock:write", "catalog:write"]}),
    )
    .await;
    let claude = created["key"].as_str().unwrap();

    let op = call_ok(
        &app,
        claude,
        "move_stock",
        json!({"request_id": "c1", "item_id": item, "quantity": 2, "from_location_id": bin}),
    )
    .await;
    assert_eq!(op["actor_id"], agent["id"], "history shows Claude did it");
}

#[tokio::test]
async fn get_location_by_code_lists_what_is_there() {
    let (app, key, _, _) = stocked_lab().await;
    let location = call_ok(&app, &key, "get_location", json!({"code": "P1-001"})).await;
    assert_eq!(location["contents"][0]["name"], "Resistor 10 kΩ 0805");
    assert_eq!(location["contents"][0]["quantity"], 20);

    let missing = call(&app, &key, "get_location", json!({"code": "P9"})).await;
    assert!(missing.is_error, "{}", missing.text);
}

#[tokio::test]
async fn creating_the_same_item_twice_says_it_already_exists() {
    // A retried create_item mustn't make a duplicate.
    let (app, key, _, _) = stocked_lab().await;
    let again = call(
        &app,
        &key,
        "create_item",
        json!({"name": "Resistor 10 kΩ 0805", "category": "resistor",
        "tracking": "quantity", "measure": "pcs"}),
    )
    .await;
    assert!(again.is_error);
    assert!(again.text.contains("already"), "{}", again.text);
}

// ---- M6 tools ----

#[tokio::test]
async fn set_level_records_an_undoable_operation() {
    let (app, key, _, bin) = stocked_lab().await;
    let ipa = call_ok(
        &app,
        &key,
        "create_item",
        json!({"name": "Isopropyl alcohol", "category": "consumable", "tracking": "level"}),
    )
    .await;

    let op = call_ok(
        &app,
        &key,
        "set_level",
        json!({"request_id": "l1", "item_id": ipa["id"], "location_id": bin, "level": "plenty"}),
    )
    .await;
    assert_eq!(op["lines"][0]["delta"], 2);
    let op = call_ok(
        &app,
        &key,
        "set_level",
        json!({"request_id": "l2", "item_id": ipa["id"], "location_id": bin, "level": "low"}),
    )
    .await;
    assert_eq!(op["lines"][0]["delta"], -1);
    assert_eq!(
        call_ok(&app, &key, "get_item", json!({"item_id": ipa["id"]})).await["free"],
        1
    );

    let same = call(
        &app,
        &key,
        "set_level",
        json!({"request_id": "l3", "item_id": ipa["id"], "location_id": bin, "level": "low"}),
    )
    .await;
    assert!(same.is_error, "already low: {}", same.text);
}

#[tokio::test]
async fn add_and_update_units() {
    let (app, key, _, bin) = stocked_lab().await;
    let pla = call_ok(
        &app,
        &key,
        "create_item",
        json!({"name": "PLA black 1 kg", "category": "filament",
        "tracking": "unit", "measure": "g"}),
    )
    .await;
    let roll = call_ok(
        &app,
        &key,
        "add_unit",
        json!({"item_id": pla["id"], "label": "PLA-BK-01", "location_id": bin, "remaining": 1000}),
    )
    .await;
    assert_eq!(roll["remaining"], 1000);

    let op = call_ok(&app, &key, "update_unit",
        json!({"request_id": "u1", "unit_id": roll["id"], "remaining": 640, "reason": "printed a bracket"})).await;
    assert_eq!(op["unit_changes"][0]["to_remaining"], 640);

    let op = call_ok(
        &app,
        &key,
        "update_unit",
        json!({"request_id": "u2", "unit_id": roll["id"], "remove_location": true}),
    )
    .await;
    assert_eq!(op["unit_changes"][0]["to_location_id"], Value::Null);

    let iron = call_ok(
        &app,
        &key,
        "create_item",
        json!({"name": "Soldering iron Pinecil", "category": "tool", "tracking": "unit"}),
    )
    .await;
    call_ok(&app, &key, "add_unit", json!({"item_id": iron["id"]})).await;
    let item = call_ok(&app, &key, "get_item", json!({"item_id": iron["id"]})).await;
    assert_eq!(
        (item["total"].as_i64(), item["free"].as_i64()),
        (Some(1), Some(1))
    );
}

#[tokio::test]
async fn shopping_list_tool() {
    let (app, key, _, _) = stocked_lab().await;
    call_ok(
        &app,
        &key,
        "create_item",
        json!({"name": "Capacitor 100 nF 50 V 0805", "category": "capacitor",
        "tracking": "quantity", "measure": "pcs", "min_quantity": 100}),
    )
    .await;
    let list = call_ok(&app, &key, "shopping_list", json!({})).await;
    assert_eq!(list[0]["name"], "Capacitor 100 nF 50 V 0805");
    assert_eq!(list[0]["need"], 100);
}

// ---- M9: archiving, deleting and editing locations ----

/// The tools/list entry for one tool.
async fn tool_info(app: &Router, key: &str, name: &str) -> Value {
    let (_, message) = rpc(app, Some(key), "tools/list", None, json!({})).await;
    message["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("no {name} tool"))
        .clone()
}

#[tokio::test]
async fn delete_tools_are_marked_destructive_and_ask_for_confirmation() {
    let (app, key) = owner_app().await;
    for name in ["delete_item", "delete_location"] {
        let tool = tool_info(&app, &key, name).await;
        assert_eq!(tool["annotations"]["destructiveHint"], true, "{tool}");
        assert_eq!(tool["annotations"]["readOnlyHint"], false, "{tool}");
        let description = tool["description"].as_str().unwrap().to_lowercase();
        assert!(description.contains("confirm"), "{name}: {description}");
    }
    let archive = tool_info(&app, &key, "archive_item").await;
    assert_ne!(archive["annotations"]["destructiveHint"], true, "{archive}");
}

#[tokio::test]
async fn archive_item_hides_it_from_search() {
    let (app, key, item, _) = stocked_lab().await;
    let archived = call_ok(&app, &key, "archive_item", json!({"item_id": item})).await;
    assert!(archived["archived_at"].is_string(), "{archived}");
    let found = call_ok(&app, &key, "search_items", json!({"query": "10k"})).await;
    assert_eq!(found.as_array().unwrap().len(), 0, "{found}");
    // Still there, with its history.
    call_ok(&app, &key, "get_item", json!({"item_id": item})).await;
}

#[tokio::test]
async fn delete_item_removes_it() {
    let (app, key, item, _) = stocked_lab().await;
    call_ok(&app, &key, "delete_item", json!({"item_id": item})).await;
    let gone = call(&app, &key, "get_item", json!({"item_id": item})).await;
    assert!(gone.is_error, "{}", gone.text);
    let again = call(&app, &key, "delete_item", json!({"item_id": item})).await;
    assert!(again.is_error);
}

#[tokio::test]
async fn delete_location_refuses_one_that_holds_something() {
    let (app, key, item, bin) = stocked_lab().await;
    let refused = call(&app, &key, "delete_location", json!({"location_id": bin})).await;
    assert!(refused.is_error);
    assert!(
        refused.text.contains("move_stock") || refused.text.contains("Resistor"),
        "says what to do: {}",
        refused.text
    );

    call_ok(
        &app,
        &key,
        "move_stock",
        json!({"request_id": "empty", "item_id": item, "quantity": 20, "from_location_id": bin}),
    )
    .await;
    call_ok(&app, &key, "delete_location", json!({"location_id": bin})).await;
    let locations = call_ok(&app, &key, "list_locations", json!({})).await;
    assert!(
        locations
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["code"] != "P1-001"),
        "{locations}"
    );
}

#[tokio::test]
async fn update_location_renames_and_moves() {
    let (app, key, _, bin) = stocked_lab().await;
    let p2 = call_ok(
        &app,
        &key,
        "create_location",
        json!({"code": "P2", "kind": "storage", "name": "Shelf 2"}),
    )
    .await;
    let updated = call_ok(
        &app,
        &key,
        "update_location",
        json!({
        "location_id": bin, "code": "P2-001", "name": "Small bin", "parent_id": p2["id"],
        "description": "Resistors"}),
    )
    .await;
    assert_eq!(updated["code"], "P2-001");
    assert_eq!(updated["name"], "Small bin");
    assert_eq!(updated["parent_id"], p2["id"]);
    assert_eq!(updated["description"], "Resistors");

    // Only the fields given change.
    let renamed = call_ok(
        &app,
        &key,
        "update_location",
        json!({"location_id": bin, "name": "Resistor bin"}),
    )
    .await;
    assert_eq!(renamed["code"], "P2-001");
    assert_eq!(renamed["description"], "Resistors");

    let cycle = call(
        &app,
        &key,
        "update_location",
        json!({"location_id": p2["id"], "parent_id": bin}),
    )
    .await;
    assert!(cycle.is_error, "{}", cycle.text);
}

#[tokio::test]
async fn viewer_cant_archive_delete_or_update() {
    let (app, owner, item, bin) = stocked_lab().await;
    let (_, viewer) = user_with_role(&app, &owner, "viewer").await;
    for (tool, args) in [
        ("archive_item", json!({"item_id": item})),
        ("delete_item", json!({"item_id": item})),
        ("delete_location", json!({"location_id": bin})),
        ("update_location", json!({"location_id": bin, "name": "x"})),
    ] {
        let refused = call(&app, &viewer, tool, args).await;
        assert!(refused.is_error, "{tool}");
        assert!(
            refused.text.contains("not allowed"),
            "{tool}: {}",
            refused.text
        );
    }
}
