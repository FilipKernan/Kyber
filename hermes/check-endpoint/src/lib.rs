//! Build step 1 preflight: is this local endpoint good enough for Hermes?
//!
//! Checks, in order:
//!   1. `/v1/models` answers        -> prints the model id to pass to setup-profile.sh
//!   2. context window >= 64,000    -> Hermes refuses smaller windows (llama.cpp `/props` only)
//!   3. a forced tool call comes back as `tool_calls`, not as JSON text in `content`
//!
//! Exit code 0 only if every check that could run passed.

use std::io::Write;
use std::time::Duration;

use serde_json::{Value, json};

pub const HERMES_MIN_CTX: i64 = 64_000;
const TOOL_NAME: &str = "get_weather";

pub struct Options {
    pub base_url: String,
    pub model: Option<String>,
    pub tries: i64,
}

fn weather_tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": TOOL_NAME,
            "description": "Get the current weather for a city.",
            "parameters": {
                "type": "object",
                "properties": {"city": {"type": "string"}},
                "required": ["city"],
            },
        },
    })
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(true).build().into()
}

fn get(agent: &ureq::Agent, url: &str, timeout: Duration) -> anyhow::Result<Value> {
    Ok(agent
        .get(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Authorization", "Bearer local")
        .call()?
        .body_mut()
        .read_json()?)
}

fn post(agent: &ureq::Agent, url: &str, body: &Value, timeout: Duration) -> anyhow::Result<Value> {
    Ok(agent
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Authorization", "Bearer local")
        .send_json(body)?
        .body_mut()
        .read_json()?)
}

/// `http://host:8080/v1` -> `http://host:8080` (where llama.cpp serves `/props`).
pub fn server_root(base_url: &str) -> &str {
    let base = base_url.trim_end_matches('/');
    base.strip_suffix("/v1").unwrap_or(base)
}

/// llama.cpp reports n_ctx under default_generation_settings (and sometimes top level).
pub fn ctx_from_props(props: &Value) -> Option<i64> {
    [&props["default_generation_settings"], props]
        .into_iter()
        .find_map(|src| src.get("n_ctx").and_then(Value::as_i64))
}

pub fn is_real_tool_call(choice: &Value, name: &str) -> bool {
    choice["message"]["tool_calls"]
        .as_array()
        .is_some_and(|calls| calls.iter().any(|c| c["function"]["name"] == name))
}

/// Model ids as Python prints a list, so output matches the old script: `['a', 'b']`.
fn list_repr(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| format!("'{s}'")).collect();
    format!("[{}]", quoted.join(", "))
}

pub fn run(opts: &Options, out: &mut impl Write) -> anyhow::Result<i32> {
    let agent = agent();
    let base = opts.base_url.trim_end_matches('/');
    let mut ok = true;

    // 1. models
    let models: Vec<String> = match get(&agent, &format!("{base}/models"), Duration::from_secs(120)) {
        Ok(v) => match v["data"].as_array() {
            Some(data) => {
                let ids: Option<Vec<String>> = data.iter().map(|m| m["id"].as_str().map(String::from)).collect();
                match ids {
                    Some(ids) => ids,
                    None => {
                        writeln!(out, "FAIL  /v1/models unreachable: a model has no id")?;
                        return Ok(1);
                    }
                }
            }
            None => Vec::new(),
        },
        Err(e) => {
            writeln!(out, "FAIL  /v1/models unreachable: {e}")?;
            return Ok(1);
        }
    };
    if models.is_empty() {
        writeln!(out, "FAIL  /v1/models returned no models")?;
        return Ok(1);
    }
    let model = opts.model.clone().unwrap_or_else(|| models[0].clone());
    writeln!(out, "PASS  /v1/models -> {}  (using '{model}')", list_repr(&models))?;

    // 2. context window (llama.cpp only; other servers: check their own flag)
    let n_ctx = get(
        &agent,
        &format!("{}/props", server_root(&opts.base_url)),
        Duration::from_secs(10),
    )
    .ok()
    .and_then(|p| ctx_from_props(&p));
    match n_ctx {
        None => writeln!(
            out,
            "SKIP  context window: no /props (not llama.cpp?) - check the server's context flag by hand"
        )?,
        Some(n) if n < HERMES_MIN_CTX => {
            writeln!(
                out,
                "FAIL  context window {n} < {HERMES_MIN_CTX}: raise -c (and keep -np 1)"
            )?;
            ok = false;
        }
        Some(n) => writeln!(out, "PASS  context window {n}")?,
    }

    // 3. tool calling, several times
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "What's the weather in Denver right now? Use the tool."}],
        "tools": [weather_tool()],
        "tool_choice": "auto",
        "temperature": 0.2,
        "max_tokens": 256,
    });
    let mut hits = 0;
    for _ in 0..opts.tries.max(1) {
        match post(
            &agent,
            &format!("{base}/chat/completions"),
            &body,
            Duration::from_secs(120),
        ) {
            Ok(resp) => match resp["choices"].get(0) {
                Some(choice) => hits += i64::from(is_real_tool_call(choice, TOOL_NAME)),
                None => writeln!(out, "      tool-call request failed: no choices in the response")?,
            },
            Err(e) => writeln!(out, "      tool-call request failed: {e}")?,
        }
    }
    let all = hits == opts.tries;
    ok &= all;
    let hint = if hits == 0 {
        "  (JSON in plain text? start llama-server with --jinja)"
    } else {
        ""
    };
    writeln!(
        out,
        "{}  structured tool calls {hits}/{}{hint}",
        if all { "PASS" } else { "FAIL" },
        opts.tries
    )?;

    writeln!(
        out,
        "{}",
        if ok {
            "\nReady for Hermes."
        } else {
            "\nNot ready: fix the FAIL lines first."
        }
    )?;
    Ok(if ok { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_strips_v1() {
        assert_eq!(server_root("http://h:8080/v1/"), "http://h:8080");
        assert_eq!(server_root("http://h:8080"), "http://h:8080");
    }

    #[test]
    fn ctx_prefers_generation_settings() {
        let p = json!({"n_ctx": 4096, "default_generation_settings": {"n_ctx": 65536}});
        assert_eq!(ctx_from_props(&p), Some(65536));
        assert_eq!(ctx_from_props(&json!({"n_ctx": 4096})), Some(4096));
        assert_eq!(ctx_from_props(&json!({})), None);
    }

    #[test]
    fn tool_call_detection() {
        let real = json!({"message": {"tool_calls": [{"function": {"name": "get_weather"}}]}});
        let text = json!({"message": {"content": "{\"name\": \"get_weather\"}"}});
        assert!(is_real_tool_call(&real, "get_weather"));
        assert!(!is_real_tool_call(&text, "get_weather"));
        assert!(!is_real_tool_call(&real, "other"));
    }

    #[test]
    fn python_style_list() {
        assert_eq!(list_repr(&["a".into(), "b".into()]), "['a', 'b']");
    }
}
