//! M7: GET /openapi.json describes every REST route, so the UI can generate its types.

mod common;

use std::collections::BTreeSet;

use axum::http::StatusCode;
use common::{send, test_app};
use serde_json::Value;

/// Every REST route, as in docs/PLAN.md. /mcp is described by MCP itself.
const ROUTES: &[(&str, &str)] = &[
    ("get", "/health"),
    ("get", "/openapi.json"),
    ("post", "/v1/setup"),
    ("post", "/v1/login"),
    ("post", "/v1/logout"),
    ("get", "/v1/me"),
    ("post", "/v1/me/password"),
    ("get", "/v1/export"),
    ("post", "/v1/import"),
    ("get", "/v1/users"),
    ("post", "/v1/users"),
    ("patch", "/v1/users/{id}"),
    ("get", "/v1/keys"),
    ("post", "/v1/keys"),
    ("delete", "/v1/keys/{id}"),
    ("get", "/v1/locations"),
    ("post", "/v1/locations"),
    ("get", "/v1/locations/{id}"),
    ("patch", "/v1/locations/{id}"),
    ("delete", "/v1/locations/{id}"),
    ("get", "/v1/items"),
    ("post", "/v1/items"),
    ("get", "/v1/items/{id}"),
    ("patch", "/v1/items/{id}"),
    ("delete", "/v1/items/{id}"),
    ("get", "/v1/items/{id}/units"),
    ("post", "/v1/items/{id}/units"),
    ("get", "/v1/operations"),
    ("post", "/v1/operations"),
    ("post", "/v1/operations/{id}/undo"),
    ("get", "/v1/shopping-list"),
];

/// Routes anyone may call without a key.
const PUBLIC: &[&str] = &["/health", "/openapi.json", "/v1/setup", "/v1/login"];

async fn spec() -> Value {
    let app = test_app().await;
    let (status, body) = send(&app, "GET", "/openapi.json", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn operations(spec: &Value) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for (path, item) in spec["paths"].as_object().expect("paths") {
        for method in ["get", "post", "put", "patch", "delete"] {
            if item.get(method).is_some() {
                found.insert((method.to_string(), path.clone()));
            }
        }
    }
    found
}

/// Follows a `$ref` like `#/components/schemas/Item`.
fn resolve<'a>(spec: &'a Value, schema: &'a Value) -> &'a Value {
    match schema["$ref"].as_str() {
        Some(r) => {
            let name = r.strip_prefix("#/components/schemas/").expect("schema ref");
            &spec["components"]["schemas"][name]
        }
        None => schema,
    }
}

fn response_schema<'a>(spec: &'a Value, method: &str, path: &str, status: &str) -> &'a Value {
    let schema =
        &spec["paths"][path][method]["responses"][status]["content"]["application/json"]["schema"];
    assert!(
        !schema.is_null(),
        "{method} {path} has no {status} JSON schema"
    );
    schema
}

#[tokio::test]
async fn openapi_is_served_without_a_key() {
    let spec = spec().await;
    assert!(spec["openapi"].as_str().unwrap().starts_with("3.1"));
    assert_eq!(spec["info"]["title"], "Labstash");
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn every_route_is_documented_and_nothing_else() {
    let spec = spec().await;
    let expected: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|(m, p)| (m.to_string(), p.to_string()))
        .collect();
    let found = operations(&spec);
    let missing: Vec<_> = expected.difference(&found).collect();
    let extra: Vec<_> = found.difference(&expected).collect();
    assert!(missing.is_empty(), "not documented: {missing:?}");
    assert!(
        extra.is_empty(),
        "documented but not in the list: {extra:?}"
    );
}

#[tokio::test]
async fn every_documented_route_exists() {
    // Without a key, real routes answer 401 (or 4xx for a missing body), never 404 or 405.
    let app = test_app().await;
    for (method, path) in ROUTES {
        let uri = path.replace("{id}", "1");
        let (status, body) = send(&app, &method.to_uppercase(), &uri, None, None).await;
        assert!(
            status != StatusCode::NOT_FOUND && status != StatusCode::METHOD_NOT_ALLOWED,
            "{method} {uri} answered {status}: {body}"
        );
    }
}

#[tokio::test]
async fn bearer_keys_are_required_except_on_public_routes() {
    let spec = spec().await;
    let scheme = &spec["components"]["securitySchemes"]["bearer"];
    assert_eq!(scheme["type"], "http");
    assert_eq!(scheme["scheme"], "bearer");

    for (method, path) in ROUTES {
        let op = &spec["paths"][path][method];
        let security = op["security"].as_array().cloned().unwrap_or_default();
        let needs_key = security.iter().any(|s| s.get("bearer").is_some());
        if PUBLIC.contains(path) {
            assert!(!needs_key, "{method} {path} should be public");
        } else {
            assert!(needs_key, "{method} {path} should require a bearer key");
        }
    }
}

#[tokio::test]
async fn every_operation_has_an_id_for_code_generators() {
    let spec = spec().await;
    let mut ids = BTreeSet::new();
    for (method, path) in ROUTES {
        let id = spec["paths"][path][method]["operationId"]
            .as_str()
            .unwrap_or_else(|| panic!("{method} {path} has no operationId"));
        assert!(ids.insert(id.to_string()), "operationId {id} is used twice");
    }
}

#[tokio::test]
async fn item_responses_describe_the_item() {
    let spec = spec().await;
    let list = response_schema(&spec, "get", "/v1/items", "200");
    assert_eq!(list["type"], "array");
    let item = resolve(&spec, &list["items"]);
    let props = item["properties"].as_object().expect("Item properties");
    for field in [
        "id",
        "name",
        "category",
        "tracking",
        "measure",
        "attributes",
        "min_quantity",
        "total",
        "free",
        "stock",
        "units",
    ] {
        assert!(props.contains_key(field), "Item has no {field}");
    }
    let tracking = resolve(&spec, &props["tracking"]);
    let values: Vec<&str> = tracking["enum"]
        .as_array()
        .expect("tracking is an enum")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(values, ["quantity", "level", "unit"]);
}

#[tokio::test]
async fn errors_are_documented_with_their_body() {
    let spec = spec().await;
    let error = resolve(&spec, response_schema(&spec, "post", "/v1/items", "422"));
    assert!(error["properties"]["error"].is_object(), "{error}");
    // Writes document 403 (viewer) and protected routes document 401.
    response_schema(&spec, "post", "/v1/operations", "403");
    response_schema(&spec, "get", "/v1/items", "401");
}

#[tokio::test]
async fn requests_are_described() {
    let spec = spec().await;
    let body = &spec["paths"]["/v1/operations"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    let new_op = resolve(&spec, body);
    let props = new_op["properties"]
        .as_object()
        .expect("NewOperation properties");
    for field in ["request_id", "reason", "lines", "unit_changes"] {
        assert!(props.contains_key(field), "NewOperation has no {field}");
    }
    let required: Vec<&str> = new_op["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(required.contains(&"request_id"));
}

#[tokio::test]
async fn search_parameters_are_documented() {
    let spec = spec().await;
    let params: Vec<&str> = spec["paths"]["/v1/items"]["get"]["parameters"]
        .as_array()
        .expect("search parameters")
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    for name in ["q", "category", "include_archived"] {
        assert!(params.contains(&name), "{name} missing: {params:?}");
    }
}
