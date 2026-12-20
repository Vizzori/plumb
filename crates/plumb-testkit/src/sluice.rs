//! A fake of sluice's trusted edge, scripted by the test.
//!
//! It speaks the part of sluice's contract (FEAT-0, specs/sluice/openapi.yaml) that plumb uses:
//! mutual TLS with the client certificate the scenario issued, `POST /v1/messages`, the
//! `Sluice-Team` header the trusted edge requires, and sluice's `Error` body with its codes and
//! `Retry-After`. It records every request and answers from rules the test adds; with no rule,
//! each of plumb's steps gets an answer that changes nothing (see docs/design).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures::{StreamExt, stream};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value, json};
use tokio::sync::watch;
use tower::Service;

use crate::pki::Pki;

/// One request the fake received.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub index: usize,
    pub at: Instant,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub text: String,
    pub status: u16,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn model(&self) -> &str {
        self.body.get("model").and_then(Value::as_str).unwrap_or("")
    }

    /// The tool plumb forced, which names its step (`plumb_propose`, `plumb_verify`, ...).
    pub fn tool(&self) -> &str {
        self.body
            .pointer("/tool_choice/name")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub fn contains(&self, needle: &str) -> bool {
        self.text.contains(needle)
    }
}

/// What the fake answers.
#[derive(Debug, Clone)]
pub enum Reply {
    /// A Messages answer whose one `tool_use` block carries this input.
    Tool(Value),
    /// A Messages answer with this input and these token counts.
    ToolWithUsage(Value, u64, u64),
    /// A whole Messages answer, for one no step can use: plain text, a refusal, a cut-off one.
    Message(Value),
    /// Exactly this status, these headers and this body.
    Raw {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: String,
    },
    /// The start of a good answer, and then a connection that breaks.
    BreaksOff(String),
    /// sluice's refusal.
    Error {
        status: u16,
        code: String,
        retry_after: Option<u64>,
    },
}

impl Reply {
    /// The model answered in plain text instead of using its tool.
    pub fn text(text: &str) -> Self {
        Self::Message(
            json!({"content": [{"type": "text", "text": text}], "stop_reason": "end_turn"}),
        )
    }

    /// The model refused.
    pub fn refusal() -> Self {
        Self::Message(json!({"content": [], "stop_reason": "refusal"}))
    }

    /// The model's answer, cut off at the token limit after this much of the tool's input.
    pub fn cut_off(tool: &str, input: Value) -> Self {
        Self::Message(json!({
            "content": [{"type": "tool_use", "id": "toolu_fake_cut", "name": tool, "input": input}],
            "stop_reason": "max_tokens",
        }))
    }

    pub fn error(status: u16, code: &str) -> Self {
        Self::Error {
            status,
            code: code.to_string(),
            retry_after: None,
        }
    }
}

type Matcher = Arc<dyn Fn(&Recorded) -> bool + Send + Sync>;
type Responder = Arc<dyn Fn(&Recorded) -> Reply + Send + Sync>;

struct Rule {
    matcher: Matcher,
    responder: Responder,
    remaining: Option<usize>,
    hold: Option<watch::Receiver<bool>>,
}

#[derive(Default)]
struct Script {
    rules: Vec<Rule>,
    requests: Vec<Recorded>,
    held: usize,
}

/// A rule under construction: which requests it matches.
pub struct When {
    tool: Option<String>,
    model: Option<String>,
    contains: Vec<String>,
    excludes: Vec<String>,
    times: Option<usize>,
    hold: Option<watch::Receiver<bool>>,
}

impl When {
    pub fn step(tool: &str) -> Self {
        Self {
            tool: Some(tool.to_string()),
            model: None,
            contains: vec![],
            excludes: vec![],
            times: None,
            hold: None,
        }
    }
    pub fn any() -> Self {
        Self {
            tool: None,
            model: None,
            contains: vec![],
            excludes: vec![],
            times: None,
            hold: None,
        }
    }
    pub fn model(mut self, model: &str) -> Self {
        self.model = Some(model.to_string());
        self
    }
    pub fn containing(mut self, text: &str) -> Self {
        self.contains.push(text.to_string());
        self
    }
    pub fn not_containing(mut self, text: &str) -> Self {
        self.excludes.push(text.to_string());
        self
    }
    /// Match only the next `n` requests.
    pub fn times(mut self, n: usize) -> Self {
        self.times = Some(n);
        self
    }
    /// Answer only once the gate is open.
    pub fn held(mut self, gate: watch::Receiver<bool>) -> Self {
        self.hold = Some(gate);
        self
    }
    fn matcher(&self) -> Matcher {
        let (tool, model, contains, excludes) = (
            self.tool.clone(),
            self.model.clone(),
            self.contains.clone(),
            self.excludes.clone(),
        );
        Arc::new(move |r: &Recorded| {
            tool.as_deref().is_none_or(|t| r.tool() == t)
                && model.as_deref().is_none_or(|m| r.model() == m)
                && contains.iter().all(|c| r.contains(c))
                && !excludes.iter().any(|c| r.contains(c))
        })
    }
}

#[derive(Clone)]
pub struct FakeSluice {
    pub address: SocketAddr,
    script: Arc<Mutex<Script>>,
}

impl FakeSluice {
    /// Start the fake on a free port of 127.0.0.1, accepting only clients the scenario's CA
    /// issued.
    pub async fn start(pki: &Pki) -> Result<Self, String> {
        // ring's provider lacks post-quantum key exchange; a throwaway local test edge does not
        // need it, and ring builds without a C toolchain.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(pki.ca_pem.as_bytes()) {
            roots
                .add(cert.map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        }
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        )
        .build()
        .map_err(|e| e.to_string())?;
        let chain = CertificateDer::pem_slice_iter(pki.server_cert_pem.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let key = PrivateKeyDer::from_pem_slice(pki.server_key_pem.as_bytes())
            .map_err(|e| e.to_string())?;
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)
            .map_err(|e| e.to_string())?;
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));

        let script = Arc::new(Mutex::new(Script::default()));
        // As large a request as plumb sends: how much that is, is for plumb to limit.
        let app = Router::new()
            .fallback(handle)
            .layer(DefaultBodyLimit::disable())
            .with_state(script.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    continue;
                };
                let (acceptor, app) = (acceptor.clone(), app.clone());
                tokio::spawn(async move {
                    // A client without the scenario's certificate never completes the handshake.
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let service = hyper::service::service_fn(move |request| {
                        let mut app = app.clone();
                        async move { app.call(request).await }
                    });
                    let _ = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tls), service)
                        .await;
                });
            }
        });
        Ok(Self { address, script })
    }

    pub fn url(&self) -> String {
        format!("https://127.0.0.1:{}", self.address.port())
    }

    /// Answer requests that match `when` with a fixed reply. Later rules win over earlier ones.
    pub fn on(&self, when: When, reply: Reply) {
        self.on_fn(when, move |_| reply.clone());
    }

    /// Answer requests that match `when` with a reply computed from the request.
    pub fn on_fn(
        &self,
        when: When,
        responder: impl Fn(&Recorded) -> Reply + Send + Sync + 'static,
    ) {
        let rule = Rule {
            matcher: when.matcher(),
            responder: Arc::new(responder),
            remaining: when.times,
            hold: when.hold.clone(),
        };
        self.script.lock().expect("sluice script").rules.push(rule);
    }

    /// Every request so far, in arrival order.
    pub fn requests(&self) -> Vec<Recorded> {
        self.script.lock().expect("sluice script").requests.clone()
    }

    /// Requests the fake is holding back, waiting for their gate to open.
    pub fn held(&self) -> usize {
        self.script.lock().expect("sluice script").held
    }

    /// Requests for one step, by the tool plumb forced.
    pub fn requests_for(&self, tool: &str) -> Vec<Recorded> {
        self.requests()
            .into_iter()
            .filter(|r| r.tool() == tool)
            .collect()
    }

    /// Wait until `predicate` holds over the recorded requests, or fail after `timeout`.
    pub async fn wait_for(
        &self,
        timeout: Duration,
        what: &str,
        predicate: impl Fn(&[Recorded]) -> bool,
    ) -> Vec<Recorded> {
        let deadline = Instant::now() + timeout;
        loop {
            let requests = self.requests();
            if predicate(&requests) {
                return requests;
            }
            assert!(
                Instant::now() < deadline,
                "sluice never saw {what}; it got {} request(s)",
                requests.len()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

async fn handle(
    State(script): State<Arc<Mutex<Script>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let text = String::from_utf8_lossy(&body).into_owned();
    let mut recorded = Recorded {
        index: 0,
        at: Instant::now(),
        path: uri.path().to_string(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
            .collect(),
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        text,
        status: 0,
    };

    let (reply, hold) = if recorded.path != "/v1/messages" {
        (Reply::error(404, "route_unknown"), None)
    } else if recorded.header("sluice-team").is_none_or(str::is_empty) {
        (Reply::error(400, "request_refused"), None)
    } else {
        let mut guard = script.lock().expect("sluice script");
        let chosen = guard
            .rules
            .iter_mut()
            .rev()
            .find(|rule| rule.remaining != Some(0) && (rule.matcher)(&recorded));
        match chosen {
            Some(rule) => {
                if let Some(n) = rule.remaining.as_mut() {
                    *n -= 1;
                }
                ((rule.responder)(&recorded), rule.hold.clone())
            }
            None => (default_reply(&recorded), None),
        }
    };

    let held_here = hold.is_some();
    if let Some(mut gate) = hold {
        script.lock().expect("sluice script").held += 1;
        while !*gate.borrow() {
            if gate.changed().await.is_err() {
                break;
            }
        }
    }

    if held_here {
        script.lock().expect("sluice script").held -= 1;
    }
    let response = render(&recorded, &reply);
    recorded.status = response.status().as_u16();
    {
        let mut guard = script.lock().expect("sluice script");
        recorded.index = guard.requests.len();
        guard.requests.push(recorded);
    }
    response
}

/// What each of plumb's steps gets when the test scripted nothing: an answer that adds no
/// finding, no expectation and no escalation.
fn default_reply(request: &Recorded) -> Reply {
    Reply::Tool(match request.tool() {
        "plumb_triage" => json!({"extended": false, "reasons": []}),
        "plumb_context" => json!({"expectations": [], "missing": []}),
        "plumb_propose" => json!({"candidates": []}),
        "plumb_verify" => {
            json!({"verdict": "confirmed", "confidence": 0.95, "evidence": [], "explanation": "confirmed"})
        }
        "plumb_classify" => json!({"class": "agreed", "argument": false}),
        "plumb_critic" => json!({"verdict": "accept", "reason": "narrow and supported"}),
        _ => json!({}),
    })
}

fn render(request: &Recorded, reply: &Reply) -> Response {
    let tool_answer = |input: &Value, input_tokens: u64, output_tokens: u64| {
        let body = json!({
            "id": format!("msg_fake_{}", uuid::Uuid::new_v4().simple()),
            "type": "message",
            "role": "assistant",
            "model": request.model(),
            "content": [{
                "type": "tool_use",
                "id": format!("toolu_fake_{}", uuid::Uuid::new_v4().simple()),
                "name": request.tool(),
                "input": input,
            }],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": input_tokens, "output_tokens": output_tokens},
        });
        (StatusCode::OK, axum::Json(body)).into_response()
    };
    match reply {
        Reply::Tool(input) => tool_answer(input, 1000, 200),
        Reply::ToolWithUsage(input, i, o) => tool_answer(input, *i, *o),
        Reply::Message(message) => {
            let mut body = json!({
                "id": format!("msg_fake_{}", uuid::Uuid::new_v4().simple()),
                "type": "message",
                "role": "assistant",
                "model": request.model(),
                "usage": {"input_tokens": 1000, "output_tokens": 200},
            });
            for (key, value) in message.as_object().into_iter().flatten() {
                body[key] = value.clone();
            }
            (StatusCode::OK, axum::Json(body)).into_response()
        }
        Reply::Raw {
            status,
            headers,
            body,
        } => {
            let mut response =
                (StatusCode::from_u16(*status).expect("status"), body.clone()).into_response();
            for (name, value) in headers {
                response
                    .headers_mut()
                    .insert(*name, value.parse().expect("header value"));
            }
            response
        }
        Reply::BreaksOff(start) => {
            let start = Ok(Bytes::from(start.clone()));
            let rest = async {
                // Long enough for the start to be on its way.
                tokio::time::sleep(Duration::from_millis(100)).await;
                Err(std::io::Error::other("the connection broke"))
            };
            Body::from_stream(stream::iter([start]).chain(stream::once(rest))).into_response()
        }
        Reply::Error {
            status,
            code,
            retry_after,
        } => {
            let mut response = (
                StatusCode::from_u16(*status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                axum::Json(json!({"code": code, "message": format!("fake sluice: {code}")})),
            )
                .into_response();
            if let Some(seconds) = retry_after {
                response.headers_mut().insert(
                    "retry-after",
                    seconds.to_string().parse().expect("header value"),
                );
            }
            response
        }
    }
}

/// A gate a held rule waits on; `open` releases every held answer.
pub fn gate() -> (watch::Sender<bool>, watch::Receiver<bool>) {
    watch::channel(false)
}
