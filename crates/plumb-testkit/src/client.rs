//! A thin client for plumb's HTTP contract. It returns the status and the JSON body as they
//! came, so a step can assert on exactly what plumb answered.

use reqwest::Method;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Answer {
    pub operation: String,
    pub status: u16,
    pub body: Value,
}

impl Answer {
    /// Fail with what plumb actually answered unless the status is one of `expected`.
    pub fn expect(&self, expected: &[u16]) -> &Value {
        assert!(
            expected.contains(&self.status),
            "{} answered {} where the contract promises {:?}: {}",
            self.operation,
            self.status,
            expected,
            self.body
        );
        &self.body
    }

    pub fn code(&self) -> Option<&str> {
        self.body.get("code").and_then(Value::as_str)
    }
}

#[derive(Clone)]
pub struct PlumbClient {
    pub base: String,
    http: reqwest::Client,
}

impl PlumbClient {
    pub fn new(base: impl Into<String>) -> Self {
        Self {
            base: base.into(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(90))
                .build()
                .expect("http client"),
        }
    }

    /// Send one call. `key` is the bearer key or none; `body` is JSON, raw bytes, or nothing.
    pub async fn call(
        &self,
        operation: &str,
        method: Method,
        path: &str,
        key: Option<&str>,
        body: Body,
    ) -> Answer {
        let mut request = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        request = match body {
            Body::None => request,
            Body::Json(value) => request.json(&value),
            Body::Raw(bytes, content_type) => {
                request.header("content-type", content_type).body(bytes)
            }
        };
        let response = request
            .send()
            .await
            .unwrap_or_else(|e| panic!("{operation}: plumb did not answer: {e}"));
        let status = response.status().as_u16();
        let bytes = response.bytes().await.unwrap_or_default();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Answer {
            operation: operation.to_string(),
            status,
            body,
        }
    }
}

pub enum Body {
    None,
    Json(Value),
    /// Exact bytes, so a test knows the digest of what it sent.
    Raw(Vec<u8>, &'static str),
}
