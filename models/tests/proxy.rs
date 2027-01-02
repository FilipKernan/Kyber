use std::convert::Infallible;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use futures_util::StreamExt;
use kyber_models::{Roster, proxy};
use serde_json::{Value, json};
use tokio::sync::mpsc;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// A llama-server stand-in that echoes the model it was asked for.
fn backend() -> Router {
    Router::new()
        .route(
            "/v1/chat/completions",
            post(|body: String| async move {
                let v: Value = serde_json::from_str(&body).unwrap();
                json!({"asked": v["model"], "len": body.len()}).to_string()
            }),
        )
        .route(
            "/props",
            get(|| async { r#"{"default_generation_settings":{"n_ctx":65536}}"# }),
        )
        .layer(DefaultBodyLimit::disable())
}

async fn proxy_to(backend: &str, extra: &str) -> String {
    let roster = format!(
        "listen: 127.0.0.1:0
names:
  kyber-daily:
    backend: {backend}/v1
    context: 65536
{extra}  kyber-heavy:
    unavailable: needs the rig
  kyber-overnight:
    unavailable: needs the rig
"
    );
    serve(proxy::router(Roster::parse(&roster).unwrap())).await
}

async fn chat(url: &str, body: Value) -> (u16, Value) {
    let res = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .timeout(Duration::from_secs(10))
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let text = res.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

#[tokio::test]
async fn daily_reaches_the_backend() {
    let url = proxy_to(&serve(backend()).await, "").await;
    let (status, got) = chat(&url, json!({"model": "kyber-daily"})).await;
    assert_eq!((status, got["asked"].as_str()), (200, Some("kyber-daily")));
    // Big prompts get through: 64K tokens is far past axum's 2 MB default once images are in.
    let (status, got) = chat(&url, json!({"model": "kyber-daily", "x": "a".repeat(3_000_000)})).await;
    assert_eq!(status, 200);
    assert!(got["len"].as_u64().unwrap() > 3_000_000);
}

#[tokio::test]
async fn model_setting_replaces_the_name() {
    let url = proxy_to(&serve(backend()).await, "    model: ornith\n").await;
    let (_, got) = chat(&url, json!({"model": "kyber-daily"})).await;
    assert_eq!(got["asked"], "ornith");
    // No model at all means daily.
    let (_, got) = chat(&url, json!({})).await;
    assert_eq!(got["asked"], "ornith");
}

#[tokio::test]
async fn names_without_an_engine_fail_at_once_and_say_why() {
    let url = proxy_to(&serve(backend()).await, "").await;
    for name in ["kyber-heavy", "kyber-overnight"] {
        let (status, got) = chat(&url, json!({"model": name})).await;
        assert_eq!(status, 404);
        assert_eq!(got["error"]["code"], "model_not_available");
        assert_eq!(
            got["error"]["message"],
            format!("{name} isn't available: needs the rig")
        );
    }
    let (status, got) = chat(&url, json!({"model": "ornith-1.0-9b"})).await;
    assert_eq!(status, 404);
    assert!(got["error"]["message"].as_str().unwrap().contains("kyber-daily"));
}

#[tokio::test]
async fn a_stopped_backend_is_an_error_not_a_hang() {
    let url = proxy_to("http://127.0.0.1:9", "").await;
    let (status, got) = chat(&url, json!({"model": "kyber-daily"})).await;
    assert_eq!(status, 502);
    assert!(got["error"]["message"].as_str().unwrap().contains("127.0.0.1:9"));
}

#[tokio::test]
async fn lists_the_names_and_passes_props_through() {
    let url = proxy_to(&serve(backend()).await, "").await;
    let get = async |path: &str| -> Value {
        let text = reqwest::get(format!("{url}{path}"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    let models = get("/v1/models").await;
    let ids: Vec<&str> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert_eq!(ids, kyber_models::NAMES);
    assert_eq!(models["data"][0]["context_length"], 65536);
    for path in ["/props", "/v1/props"] {
        assert_eq!(get(path).await["default_generation_settings"]["n_ctx"], 65536, "{path}");
    }
}

#[tokio::test]
async fn streams_as_the_backend_writes() {
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(4);
    let rx = std::sync::Arc::new(std::sync::Mutex::new(Some(rx)));
    let slow = Router::new().route(
        "/v1/chat/completions",
        post(move || async move {
            let mut rx = rx.lock().unwrap().take().unwrap();
            let stream = futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx));
            ([("content-type", "text/event-stream")], Body::from_stream(stream))
        }),
    );
    let url = proxy_to(&serve(slow).await, "").await;
    tx.send(Ok(Bytes::from("data: one\n\n"))).await.unwrap();
    let res = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .body(r#"{"model":"kyber-daily","stream":true}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["content-type"], "text/event-stream");
    let mut body = res.bytes_stream();
    // The backend hasn't finished, yet the first event is already here.
    let first = tokio::time::timeout(Duration::from_secs(5), body.next()).await.unwrap();
    assert_eq!(&first.unwrap().unwrap()[..], b"data: one\n\n");
}
