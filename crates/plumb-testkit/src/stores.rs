//! A fresh database and bucket per scenario, on the Postgres and the S3 store the suite runs
//! against (docker-compose.test.yml locally, service containers in CI).
//!
//! Each of plumb's six stores gets its own login role, so the daemon's deployment configuration
//! can give each context's repository a connection that only it holds (ARCH-DATA-OWNERSHIP).

use std::collections::BTreeMap;

use tokio_postgres::{Client, Config, NoTls};

use crate::short_id;

/// The contexts that own a store, by the key the deployment configuration uses.
pub const STORE_OWNERS: [&str; 6] = [
    "archive", "review", "rules", "outcomes", "tuning", "gateway",
];

pub fn admin_url() -> String {
    std::env::var("PLUMB_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:plumb@127.0.0.1:55432/postgres".to_string())
}

pub fn s3_endpoint() -> String {
    std::env::var("PLUMB_TEST_S3_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:58333".to_string())
}

pub struct Stores {
    pub database: String,
    /// Connection string per store owner, each with its own role.
    pub urls: BTreeMap<&'static str, String>,
    roles: Vec<String>,
    pub bucket: String,
    pub s3_endpoint: String,
}

async fn connect(url: &str) -> Result<Client, String> {
    let (client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .map_err(|e| format!("cannot reach the test Postgres at {url}: {e} (start it with docker compose -f docker-compose.test.yml up -d)"))?;
    tokio::spawn(connection);
    Ok(client)
}

impl Stores {
    pub async fn provision() -> Result<Self, String> {
        let admin = admin_url();
        let config: Config = admin
            .parse()
            .map_err(|e| format!("PLUMB_TEST_DATABASE_URL: {e}"))?;
        let host = match config.get_hosts().first() {
            Some(tokio_postgres::config::Host::Tcp(h)) => h.clone(),
            _ => "127.0.0.1".to_string(),
        };
        let port = config.get_ports().first().copied().unwrap_or(5432);
        let client = connect(&admin).await?;
        let id = short_id();
        let database = format!("plumb_{id}");
        client
            .batch_execute(&format!("CREATE DATABASE {database}"))
            .await
            .map_err(|e| e.to_string())?;
        let mut urls = BTreeMap::new();
        let mut roles = Vec::new();
        for owner in STORE_OWNERS {
            let role = format!("plumb_{id}_{owner}");
            let password = short_id();
            client
                .batch_execute(&format!(
                    "CREATE ROLE {role} LOGIN PASSWORD '{password}'; \
                     GRANT CONNECT, CREATE ON DATABASE {database} TO {role};"
                ))
                .await
                .map_err(|e| e.to_string())?;
            urls.insert(
                owner,
                format!("postgres://{role}:{password}@{host}:{port}/{database}"),
            );
            roles.push(role);
        }
        // Nobody but a store's owner may reach it: the public schema is closed too.
        let in_db = connect(&format!(
            "postgres://{}@{host}:{port}/{database}",
            admin_user(&admin)
        ))
        .await;
        if let Ok(c) = in_db {
            let _ = c
                .batch_execute("REVOKE ALL ON SCHEMA public FROM PUBLIC")
                .await;
        }
        Ok(Self {
            database,
            urls,
            roles,
            bucket: format!("plumb-{id}"),
            s3_endpoint: s3_endpoint(),
        })
    }

    /// A connection as one store owner's role, to check what that role can reach.
    pub async fn connect_as(&self, owner: &str) -> Result<Client, String> {
        connect(
            self.urls
                .get(owner)
                .ok_or_else(|| format!("no store owner {owner}"))?,
        )
        .await
    }

    /// Drop the database and the roles.
    pub async fn remove(&self) {
        if let Ok(client) = connect(&admin_url()).await {
            let _ = client
                .batch_execute(&format!(
                    "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                    self.database
                ))
                .await;
            for role in &self.roles {
                let _ = client
                    .batch_execute(&format!("DROP ROLE IF EXISTS {role}"))
                    .await;
            }
        }
    }
}

fn admin_user(admin: &str) -> String {
    // postgres://user:password@host:port/db → user:password
    admin
        .trim_start_matches("postgres://")
        .trim_start_matches("postgresql://")
        .split('@')
        .next()
        .unwrap_or("postgres")
        .to_string()
}
