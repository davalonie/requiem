//! First differential check against the frozen 0.X captures (#74, #92): the routes the server already
//! serves must answer with the same status, contract headers and body.

use std::path::PathBuf;

use axum::body::Body;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

fn capture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/reference/captures/0.x")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).expect("capture exists"))
        .expect("capture is JSON")
}

async fn replay(step_id: &str) {
    let reference = capture("sessions.json");
    let step = reference["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == step_id)
        .expect("step exists");
    let request = axum::http::Request::builder()
        .method(step["request"]["method"].as_str().unwrap())
        .uri(step["request"]["path"].as_str().unwrap())
        .body(Body::empty())
        .unwrap();
    let response = requiem_server::app().oneshot(request).await.unwrap();
    assert_eq!(
        response.status().as_u16() as u64,
        step["status"].as_u64().unwrap(),
        "{step_id}: status"
    );
    for (name, expected) in step["headers"].as_object().unwrap() {
        let got = response
            .headers()
            .get(name.as_str())
            .map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(
            got.as_deref(),
            expected.as_str(),
            "{step_id}: header {name}"
        );
    }
    for name in [
        "content-security-policy",
        "cache-control",
        "x-frame-options",
    ] {
        assert_eq!(
            response.headers().contains_key(name),
            step["headers"].get(name).is_some(),
            "{step_id}: header {name} presence"
        );
    }
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).expect("JSON body");
    assert_eq!(json, step["body"]["json"], "{step_id}: body");
}

#[tokio::test]
async fn health_matches_0x() {
    replay("health").await;
}

#[tokio::test]
async fn version_matches_0x() {
    replay("version").await;
}
