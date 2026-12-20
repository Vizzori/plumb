//! A plain HTTP server that records every request it gets. A URL a test puts into a request
//! points here, so "plumb makes no request to that URL" is observed, not assumed.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request, State};

#[derive(Clone)]
pub struct Canary {
    pub address: SocketAddr,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Canary {
    pub async fn start() -> Result<Self, String> {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let app = Router::new()
            .fallback(
                |State(hits): State<Arc<Mutex<Vec<String>>>>, request: Request| async move {
                    hits.lock()
                        .expect("canary lock")
                        .push(request.uri().to_string());
                    "canary"
                },
            )
            .with_state(hits.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { address, hits })
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.address, path)
    }

    /// Every path requested so far.
    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().expect("canary lock").clone()
    }
}
