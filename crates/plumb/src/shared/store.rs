//! A context's own Postgres connection pool. Each context gets the connection string of its own
//! database role from the deployment configuration, creates its own schema, and no other.

use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use tokio_postgres::NoTls;

use crate::port::PortError;

/// The pool of one context's repository.
#[derive(Clone)]
pub struct Store {
    pool: Pool,
}

impl Store {
    /// Connect with the context's own role and run its schema statements.
    pub async fn open(url: &str, schema: &str) -> Result<Self, String> {
        let config: tokio_postgres::Config =
            url.parse().map_err(|e| format!("store {schema}: {e}"))?;
        let manager = Manager::from_config(
            config,
            NoTls,
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        let pool = Pool::builder(manager)
            .max_size(8)
            .build()
            .map_err(|e| format!("store {schema}: {e}"))?;
        let store = Self { pool };
        let client = store
            .pool
            .get()
            .await
            .map_err(|e| format!("store {schema}: cannot connect: {e}"))?;
        client
            .batch_execute(&format!(
                "CREATE SCHEMA IF NOT EXISTS {schema}; SET search_path TO {schema};"
            ))
            .await
            .map_err(|e| format!("store {schema}: {e}"))?;
        Ok(store)
    }

    pub async fn migrate(&self, statements: &str) -> Result<(), String> {
        let client = self.client().await.map_err(|e| e.to_string())?;
        client
            .batch_execute(statements)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn client(&self) -> Result<deadpool_postgres::Object, PortError> {
        self.pool
            .get()
            .await
            .map_err(|e| PortError::Failed(format!("store: {e}")))
    }
}

/// A store failure as a port error.
pub fn failed(error: tokio_postgres::Error) -> PortError {
    PortError::Failed(format!("store: {error}"))
}
