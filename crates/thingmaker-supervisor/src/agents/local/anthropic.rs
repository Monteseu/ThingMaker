//! Claude Code omits disabled thinking from Anthropic requests. Ollama
//! interprets that as its model default, so send the local choice explicitly.

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, Uri},
    response::Response,
    routing::post,
};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::{net::TcpListener, task::JoinHandle};

pub(crate) struct ThinkingRelay {
    pub(crate) address: String,
    server: JoinHandle<()>,
}

impl Drop for ThinkingRelay {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[derive(Clone)]
struct Upstream {
    address: String,
    client: reqwest::Client,
    effort: String,
}

impl ThinkingRelay {
    pub(crate) async fn start(address: &str, effort: &str) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|error| error.to_string())?;
        let local = listener.local_addr().map_err(|error| error.to_string())?;
        let upstream = Upstream {
            address: address.trim_end_matches('/').to_owned(),
            client: reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5)).build().map_err(|error| error.to_string())?,
            effort: effort.to_owned(),
        };
        let app = Router::new()
            .route("/v1/messages", post(forward))
            .route("/v1/messages/count_tokens", post(forward))
            .layer(DefaultBodyLimit::disable())
            .with_state(upstream);
        let server = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
        Ok(Self { address: format!("http://{local}"), server })
    }
}

async fn forward(
    State(upstream): State<Upstream>,
    uri: Uri,
    headers: HeaderMap,
    Json(mut body): Json<Map<String, Value>>,
) -> Result<Response, StatusCode> {
    if uri.path() == "/v1/messages" {
        set_thinking(&mut body, &upstream.effort);
    }
    let mut request = upstream.client.post(format!("{}{uri}", upstream.address)).json(&body);
    for name in ["anthropic-version", "anthropic-beta", "accept"] {
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
    }
    let result = request.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    let mut response = Response::builder().status(result.status());
    for name in ["content-type", "request-id"] {
        if let Some(value) = result.headers().get(name) {
            response = response.header(name, value);
        }
    }
    response.body(Body::from_stream(result.bytes_stream())).map_err(|_| StatusCode::BAD_GATEWAY)
}

fn set_thinking(body: &mut Map<String, Value>, effort: &str) {
    let thinking = match effort {
        "off" => json!({ "type": "disabled" }),
        "on" => json!({ "type": "enabled", "budget_tokens": 1024 }),
        _ => json!({ "type": "adaptive" }),
    };
    body.insert("thinking".into(), thinking);
    if matches!(effort, "off" | "on") {
        if let Some(config) = body.get_mut("output_config").and_then(Value::as_object_mut) {
            config.remove("effort");
        }
    } else {
        let config = body.entry("output_config").or_insert_with(|| json!({}));
        if !config.is_object() {
            *config = json!({});
        }
        config["effort"] = json!(effort);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_the_reasoning_choice_and_preserves_structured_output() {
        let original = json!({ "output_config": { "effort": "high", "format": "schema" } });
        for (effort, kind) in [("off", "disabled"), ("on", "enabled"), ("xhigh", "adaptive")] {
            let mut request = original.clone();
            set_thinking(request.as_object_mut().unwrap(), effort);
            assert_eq!(request["thinking"]["type"], kind);
            assert_eq!(request["output_config"]["format"], "schema");
            assert_eq!(request["output_config"]["effort"].as_str(), (effort == "xhigh").then_some(effort));
        }
    }
}
