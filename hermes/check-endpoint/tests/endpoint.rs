//! The preflight against a fake llama-server.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use kyber_check_endpoint::{Options, run};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
struct Fake {
    n_ctx: Option<i64>,
    /// how many of the chat requests answer with a real tool call
    good_calls: usize,
}

fn serve(fake: Fake) -> String {
    let srv = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", srv.server_addr().to_ip().unwrap());
    let chats = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        for req in srv.incoming_requests() {
            let (status, body): (u16, Value) = match req.url() {
                "/v1/models" => (200, json!({"data": [{"id": "qwen"}, {"id": "other"}]})),
                "/props" => match fake.n_ctx {
                    Some(n) => (200, json!({"default_generation_settings": {"n_ctx": n}})),
                    None => (404, json!({})),
                },
                "/v1/chat/completions" => {
                    let i = chats.fetch_add(1, Ordering::SeqCst);
                    let msg = if i < fake.good_calls {
                        json!({"tool_calls": [{"type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"Denver\"}"}}]})
                    } else {
                        json!({"content": "{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Denver\"}}"})
                    };
                    (200, json!({"choices": [{"message": msg}]}))
                }
                _ => (404, json!({})),
            };
            let header = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
            req.respond(
                tiny_http::Response::from_string(body.to_string())
                    .with_status_code(status)
                    .with_header(header),
            )
            .unwrap();
        }
    });
    url
}

fn check(fake: Fake, tries: i64) -> (i32, String) {
    let url = serve(fake);
    let opts = Options {
        base_url: format!("{url}/v1"),
        model: None,
        tries,
    };
    let mut out = Vec::new();
    let code = run(&opts, &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn ready_endpoint_passes() {
    let (code, out) = check(
        Fake {
            n_ctx: Some(65536),
            good_calls: 5,
        },
        5,
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("PASS  /v1/models -> ['qwen', 'other']  (using 'qwen')"),
        "{out}"
    );
    assert!(out.contains("PASS  context window 65536"));
    // scripts/kyber-up.sh greps for these two
    assert!(out.contains("PASS  structured tool calls 5/5"));
    assert!(out.contains("Ready for Hermes."));
}

#[test]
fn small_context_and_flaky_tools_fail() {
    let (code, out) = check(
        Fake {
            n_ctx: Some(8192),
            good_calls: 3,
        },
        5,
    );
    assert_eq!(code, 1);
    assert!(out.contains("FAIL  context window 8192 < 64000"));
    assert!(out.contains("FAIL  structured tool calls 3/5\n"), "{out}");
    assert!(out.contains("Not ready"));
}

#[test]
fn no_props_skips_and_text_tools_hint() {
    let (code, out) = check(
        Fake {
            n_ctx: None,
            good_calls: 0,
        },
        2,
    );
    assert_eq!(code, 1);
    assert!(out.contains("SKIP  context window"));
    assert!(out.contains("structured tool calls 0/2  (JSON in plain text? start llama-server with --jinja)"));
}

#[test]
fn unreachable_server_fails_fast() {
    let opts = Options {
        base_url: "http://127.0.0.1:9/v1".into(),
        model: None,
        tries: 5,
    };
    let mut out = Vec::new();
    assert_eq!(run(&opts, &mut out).unwrap(), 1);
    assert!(
        String::from_utf8(out)
            .unwrap()
            .starts_with("FAIL  /v1/models unreachable")
    );
}
