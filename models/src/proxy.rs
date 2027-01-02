//! The proxy that answers to the three names.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::{NAMES, Roster, Slot};

const DEFAULT: &str = "kyber-daily";
const MAX_BODY: usize = 64 * 1024 * 1024;

struct Proxy {
    roster: Roster,
    client: reqwest::Client,
}

pub fn router(roster: Roster) -> Router {
    // Backends are local: ignore any proxy from the environment. Only connecting has a time
    // limit; a long prompt on a small card may take many minutes to answer.
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .expect("HTTP client without TLS");
    Router::new()
        .route("/v1/models", get(models))
        .route("/props", get(daily_get))
        .route("/v1/props", get(daily_get))
        .route("/health", get(daily_get))
        .route("/v1/{*path}", post(forward))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(Arc::new(Proxy { roster, client }))
}

fn error(status: StatusCode, code: &str, message: String) -> Response {
    let body = json!({"error": {"message": message, "type": "invalid_request_error", "code": code}});
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

async fn models(State(proxy): State<Arc<Proxy>>) -> Response {
    let data: Vec<Value> = NAMES
        .iter()
        .map(|&name| {
            let mut m = json!({"id": name, "object": "model", "owned_by": "kyber"});
            if let Some(context) = proxy.roster.names[name].context {
                m["context_length"] = json!(context);
            }
            m
        })
        .collect();
    let body = json!({"object": "list", "data": data});
    ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

/// `http://host:8080/v1` -> `http://host:8080`.
fn root(backend: &str) -> &str {
    let base = backend.trim_end_matches('/');
    base.strip_suffix("/v1").unwrap_or(base)
}

/// Hermes reads the context window from llama-server's `/props`, so pass that through.
async fn daily_get(State(proxy): State<Arc<Proxy>>, uri: Uri) -> Response {
    match &proxy.roster.names[DEFAULT].backend {
        Some(backend) => {
            let url = format!("{}{}", root(backend), uri.path().trim_start_matches("/v1"));
            let req = proxy.client.get(&url).timeout(Duration::from_secs(10));
            relay(req, DEFAULT, backend).await
        }
        None => error(
            StatusCode::NOT_FOUND,
            "not_found",
            "no engine behind kyber-daily".into(),
        ),
    }
}

async fn forward(State(proxy): State<Arc<Proxy>>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let Ok(Value::Object(mut request)) = serde_json::from_slice::<Value>(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the body isn't a JSON object".into(),
        );
    };
    let name = match request.get("model").and_then(Value::as_str) {
        Some(m) if !m.is_empty() => m.to_string(),
        _ => DEFAULT.to_string(),
    };
    let Some(Slot {
        backend,
        model,
        unavailable,
        ..
    }) = proxy.roster.names.get(&name)
    else {
        let message = format!("no model named {name}; use {}", NAMES.join(", "));
        return error(StatusCode::NOT_FOUND, "model_not_found", message);
    };
    // 404, not 503: clients retry 5xx, and this won't change by waiting.
    let Some(backend) = backend else {
        let why = unavailable.as_deref().unwrap_or("no engine");
        let message = format!("{name} isn't available: {why}");
        return error(StatusCode::NOT_FOUND, "model_not_available", message);
    };
    let body = match model {
        Some(model) => {
            request.insert("model".into(), json!(model));
            Bytes::from(Value::Object(request).to_string())
        }
        None => body,
    };
    let path = uri.path().trim_start_matches("/v1");
    let mut req = proxy
        .client
        .post(format!("{}{path}", backend.trim_end_matches('/')))
        .header(header::CONTENT_TYPE.as_str(), "application/json")
        .body(body);
    if let Some(auth) = headers.get(header::AUTHORIZATION) {
        req = req.header(header::AUTHORIZATION.as_str(), auth.as_bytes());
    }
    relay(req, &name, backend).await
}

/// Send to the backend and stream the answer back as it arrives.
async fn relay(req: reqwest::RequestBuilder, name: &str, backend: &str) -> Response {
    match req.send().await {
        Ok(res) => {
            let mut out = Response::builder().status(res.status().as_u16());
            if let Some(kind) = res.headers().get(header::CONTENT_TYPE.as_str()) {
                out = out.header(header::CONTENT_TYPE, kind.as_bytes());
            }
            out.body(Body::from_stream(res.bytes_stream()))
                .expect("status and header from a response")
        }
        Err(e) => {
            let message = format!("the engine behind {name} ({backend}) isn't answering: {e}. Is the model server up?");
            error(StatusCode::BAD_GATEWAY, "backend_down", message)
        }
    }
}
