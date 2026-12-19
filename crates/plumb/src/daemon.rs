//! The composition root: builds the contexts from the deployment configuration and wires each
//! one to the ports of its dependencies.

use std::sync::Arc;

use axum::Router;
use tokio::net::TcpListener;

use crate::archive::{ArchivePort, StubArchive};
use crate::config::DeploymentConfig;
use crate::gateway::{ModelPort, StubModelAccess};
use crate::intake;
use crate::outcomes::{OutcomesPort, StubOutcomes};
use crate::review::{ReviewPort, StubReview};
use crate::rules::{RulesPort, StubRules};

/// The ports of the assembled contexts. The daemon uses them to wire contexts together; the
/// contract-level tests use them to observe what the HTTP contract does not expose.
#[derive(Clone)]
pub struct Ports {
    pub archive: Arc<dyn ArchivePort>,
    pub review: Arc<dyn ReviewPort>,
    pub rules: Arc<dyn RulesPort>,
    pub outcomes: Arc<dyn OutcomesPort>,
    pub model: Arc<dyn ModelPort>,
}

/// The assembled daemon.
pub struct Daemon {
    ports: Ports,
    router: Router,
}

impl Daemon {
    /// Build every context from the deployment configuration.
    pub async fn assemble(_config: DeploymentConfig) -> Result<Self, std::io::Error> {
        Ok(Self {
            ports: Ports {
                archive: Arc::new(StubArchive),
                review: Arc::new(StubReview),
                rules: Arc::new(StubRules),
                outcomes: Arc::new(StubOutcomes),
                model: Arc::new(StubModelAccess),
            },
            router: intake::http::router(),
        })
    }

    pub fn ports(&self) -> Ports {
        self.ports.clone()
    }

    /// Serve the HTTP contract until the process ends.
    pub async fn serve(self, listener: TcpListener) -> std::io::Result<()> {
        axum::serve(listener, self.router).await
    }

    /// Serve the HTTP contract until `shutdown` resolves, then finish the calls in flight.
    pub async fn serve_until(
        self,
        listener: TcpListener,
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        axum::serve(listener, self.router)
            .with_graceful_shutdown(shutdown)
            .await
    }
}
