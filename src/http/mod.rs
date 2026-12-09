//! REST handlers: parse the request, call `domain`, shape the response.

pub mod backup;
pub mod extract;
pub mod items;
pub mod keys;
pub mod locations;
pub mod openapi;
pub mod operations;
pub mod units;
pub mod users;

use axum::http::{HeaderValue, Method, header};
use tower_http::cors::{AllowOrigin, CorsLayer};

/// Lets the browser UI on `origins` call the REST API with a Bearer key.
/// No cookies are used, so credentials stay off. Unknown origins get no CORS
/// headers, and the browser refuses to show them the response.
pub fn cors(origins: &[String]) -> CorsLayer {
    let origins: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([Method::GET, Method::POST, Method::PATCH, Method::DELETE])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
        .max_age(std::time::Duration::from_secs(3600))
}
