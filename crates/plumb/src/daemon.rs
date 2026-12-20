//! The composition root: builds the contexts from the deployment configuration and wires each
//! one to the ports of its dependencies, which point one way (ARCH-PORTS-ONLY): intake to
//! archive, review, outcomes and rules; tuning to outcomes, archive, review, rules and model
//! access; outcomes to archive, review, rules and model access; review to archive, rules and
//! model access.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use tokio::net::TcpListener;

use crate::archive::{Archive, ArchivePort};
use crate::config::{DeploymentConfig, KeyRole};
use crate::gateway::{ModelAccess, ModelPort};
use crate::intake::{self, Dispatcher, Keys};
use crate::outcomes::{Outcomes, OutcomesPort};
use crate::project::ProjectRef;
use crate::review::{Review, ReviewPort};
use crate::rules::{Registry, RulesPort};
use crate::tuning::Tuning;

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
    /// Build every context from the deployment configuration and start Tuning's scheduler.
    pub async fn assemble(config: DeploymentConfig) -> Result<Self, std::io::Error> {
        let err = |e: String| std::io::Error::other(e);
        let archive: Arc<dyn ArchivePort> = Arc::new(Archive::open(&config).await.map_err(err)?);
        let rules: Arc<dyn RulesPort> =
            Arc::new(Registry::open(&config.stores.rules).await.map_err(err)?);
        let model: Arc<dyn ModelPort> = Arc::new(ModelAccess::open(&config).await.map_err(err)?);
        let review: Arc<dyn ReviewPort> = Arc::new(
            Review::open(
                &config.stores.review,
                archive.clone(),
                rules.clone(),
                model.clone(),
            )
            .await
            .map_err(err)?,
        );
        let outcomes: Arc<dyn OutcomesPort> = Arc::new(
            Outcomes::open(
                &config.stores.outcomes,
                archive.clone(),
                review.clone(),
                rules.clone(),
                model.clone(),
            )
            .await
            .map_err(err)?,
        );
        let tuning = Arc::new(
            Tuning::open(
                &config.stores.tuning,
                outcomes.clone(),
                archive.clone(),
                review.clone(),
                rules.clone(),
                model.clone(),
            )
            .await
            .map_err(err)?,
        );
        let mut projects: Vec<ProjectRef> = config
            .keys
            .iter()
            .filter(|k| k.role != KeyRole::Organization)
            .filter_map(|k| {
                k.project
                    .as_ref()
                    .map(|p| ProjectRef::new(&k.organization, p))
            })
            .collect();
        projects.sort_by(|a, b| (&a.organization, &a.project).cmp(&(&b.organization, &b.project)));
        projects.dedup();
        tuning.schedule(
            Duration::from_secs(config.tuning.sweep_every_seconds),
            projects,
        );
        let dispatcher = Dispatcher {
            archive: archive.clone(),
            review: review.clone(),
            outcomes: outcomes.clone(),
            rules: rules.clone(),
        };
        let router = intake::http::router(
            Keys::new(config.keys.clone()),
            config.server.max_body_bytes,
            dispatcher,
        );
        Ok(Self {
            ports: Ports {
                archive,
                review,
                rules,
                outcomes,
                model,
            },
            router,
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
