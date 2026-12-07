mod common;

use axum::http::StatusCode;
use common::{send, test_app};

#[tokio::test]
async fn health_answers_ok() {
    let app = test_app().await;
    let (status, body) = send(&app, "GET", "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok");
}
