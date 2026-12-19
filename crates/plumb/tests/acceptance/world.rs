//! The state one scenario runs in, and the setup every level shares.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use plumb_testkit::canary::Canary;
use plumb_testkit::client::{Answer, Body, PlumbClient};
use plumb_testkit::deployment::{Deployment, Profile, ProjectKeys};
use plumb_testkit::pki::Pki;
use plumb_testkit::process::DaemonProcess;
use plumb_testkit::sluice::FakeSluice;
use plumb_testkit::stores::Stores;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::change::ChangeDraft;
use crate::levels::Level;
use crate::model_script::{self, ModelScript};

pub const ORG: &str = "org-1";
/// The scenario's projects: A is the one most scenarios use; B exists for isolation.
pub const A: usize = 0;
pub const B: usize = 1;
pub const PROJECTS: [&str; 2] = ["proj-a", "proj-b"];

/// The model each step uses unless a scenario says otherwise. Each step has its own model so
/// the fake edge can tell the steps apart (docs/design/feat-1-test-skeleton.md, choice 1).
pub const MODELS: [(&str, &str, &str); 6] = [
    ("triage", "family-a", "triage-model"),
    ("context", "family-a", "context-model"),
    ("propose", "family-a", "proposer-model"),
    ("verify", "family-b", "verifier-model"),
    ("classify", "family-a", "classifier-model"),
    ("critic", "family-b", "critic-model"),
];

/// What the deployment will hold, decided by Given steps before plumb starts.
pub struct DeploymentPlan {
    pub profiles: Vec<Profile>,
    pub teams: Vec<(String, String, String, String)>,
    pub prices: BTreeMap<String, (f64, f64)>,
}

impl Default for DeploymentPlan {
    fn default() -> Self {
        let mut prices = BTreeMap::new();
        for (_, _, model) in MODELS {
            prices.insert(model.to_string(), (1.0, 1.0));
        }
        Self {
            profiles: vec![Profile {
                name: "trusted".into(),
                format: "messages".into(),
            }],
            teams: PROJECTS
                .iter()
                .zip(["team-a", "team-b"])
                .map(|(p, t)| (ORG.into(), p.to_string(), "trusted".into(), t.to_string()))
                .collect(),
            prices,
        }
    }
}

/// A running plumb with everything around it.
pub struct Env {
    pub dir: PathBuf,
    pub stores: Stores,
    pub sluice: FakeSluice,
    pub canary: Canary,
    pub client: PlumbClient,
    pub projects: Vec<ProjectKeys>,
    pub script: Arc<ModelScript>,
    pub ports: Option<plumb::daemon::Ports>,
    process: Option<DaemonProcess>,
    _pki: Pki,
}

#[derive(Default, cucumber::World)]
pub struct PlumbWorld {
    pub level: Level,
    pub plan: DeploymentPlan,
    pub env: Option<Env>,
    /// The project configuration each project registers before its first review.
    pub configs: [Value; 2],
    pub config_versions: [Option<i64>; 2],
    pub change: Option<ChangeDraft>,
    pub answer: Option<Answer>,
    pub result: Option<Value>,
    pub previous: Option<Value>,
    /// Named values a scenario carries from one step to the next.
    pub notes: BTreeMap<String, Value>,
    pub held: Option<watch::Sender<bool>>,
    pub unit: Option<Box<dyn std::any::Any + Send + Sync>>,
    pub model_check: Option<(i32, String)>,
}

impl fmt::Debug for PlumbWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlumbWorld")
            .field("level", &self.level)
            .field("result", &self.result)
            .field("notes", &self.notes)
            .finish_non_exhaustive()
    }
}

pub fn default_config() -> Value {
    let mut models = serde_json::Map::new();
    for (step, provider, model) in MODELS {
        models.insert(
            step.into(),
            json!({"provider": provider, "model": model, "profile": "trusted"}),
        );
    }
    json!({"parameters": {"models": models}})
}

impl PlumbWorld {
    pub fn config(&mut self, project: usize) -> &mut Value {
        if self.configs[project].is_null() {
            self.configs[project] = default_config();
        }
        &mut self.configs[project]
    }

    /// The running plumb, started on first use with the deployment the Given steps planned.
    pub async fn plumb(&mut self) -> &mut Env {
        if self.env.is_none() {
            let env = Env::start(self.level, &self.plan)
                .await
                .unwrap_or_else(|e| panic!("setup: {e}"));
            self.env = Some(env);
        }
        self.env.as_mut().expect("env")
    }

    pub fn env(&self) -> &Env {
        self.env
            .as_ref()
            .expect("plumb has not started in this scenario")
    }

    pub fn keys(&self, project: usize) -> ProjectKeys {
        self.env().projects[project].clone()
    }

    pub async fn script(&mut self) -> Arc<ModelScript> {
        self.plumb().await.script.clone()
    }

    pub async fn sluice(&mut self) -> FakeSluice {
        self.plumb().await.sluice.clone()
    }

    /// One call to plumb's contract.
    pub async fn call(
        &mut self,
        operation: &str,
        method: Method,
        path: &str,
        key: Option<String>,
        body: Body,
    ) -> Answer {
        let client = self.plumb().await.client.clone();
        client
            .call(operation, method, path, key.as_deref(), body)
            .await
    }

    /// Register the project's configuration if it is not registered yet; return its version.
    pub async fn ensure_config(&mut self, project: usize) -> i64 {
        if let Some(version) = self.config_versions[project] {
            return version;
        }
        self.register_config(project).await
    }

    /// Register the project's current configuration as a new version.
    pub async fn register_config(&mut self, project: usize) -> i64 {
        let body = self.config(project).clone();
        let key = Some(self.plumb().await.projects[project].maintainer.clone());
        let path = format!("/v1/projects/{}/config", PROJECTS[project]);
        let answer = self
            .call(
                "putProjectConfig",
                Method::PUT,
                &path,
                key,
                Body::Json(body),
            )
            .await;
        let version = answer.expect(&[200])["version"]
            .as_i64()
            .unwrap_or_else(|| panic!("putProjectConfig returned no version: {}", answer.body));
        self.config_versions[project] = Some(version);
        version
    }

    /// Publish a rule pack version with the organization key.
    pub async fn publish_pack(&mut self, pack: &str, version: &str, body: Value) -> Answer {
        let key = Some(self.plumb().await.projects[A].organization_key.clone());
        let path = format!("/v1/packs/{pack}/versions/{version}");
        self.call("putRulePack", Method::PUT, &path, key, Body::Json(body))
            .await
    }

    /// Submit the current change draft for `project`; returns plumb's answer as it came.
    pub async fn submit(&mut self, project: usize) -> Answer {
        self.ensure_config(project).await;
        let draft = self
            .change
            .clone()
            .expect("the scenario has not described a change");
        self.upload_snapshot_of(&draft).await;
        let body = draft.request();
        self.submit_body(project, serde_json::to_vec(&body).expect("json"))
            .await
    }

    /// Submit exact request bytes.
    pub async fn submit_body(&mut self, project: usize, bytes: Vec<u8>) -> Answer {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        let path = format!("/v1/projects/{}/reviews", PROJECTS[project]);
        self.call(
            "submitReview",
            Method::POST,
            &path,
            key,
            Body::Raw(bytes, "application/json"),
        )
        .await
    }

    /// Submit the current change and wait until its review leaves queued and running.
    pub async fn review(&mut self, project: usize) -> Value {
        let accepted = self.submit(project).await;
        let id = accepted.expect(&[202, 200])["id"]
            .as_str()
            .unwrap_or_else(|| panic!("submitReview returned no id: {}", accepted.body))
            .to_string();
        let result = self.wait_review(project, &id).await;
        self.previous = self.result.replace(result.clone());
        result
    }

    /// Fetch a review, waiting until it is completed or not completed.
    pub async fn wait_review(&mut self, project: usize, id: &str) -> Value {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        for _ in 0..6 {
            let answer = self
                .call(
                    "getReview",
                    Method::GET,
                    &format!("/v1/reviews/{id}?wait=30"),
                    key.clone(),
                    Body::None,
                )
                .await;
            let body = answer.expect(&[200]).clone();
            match body["status"].as_str() {
                Some("completed" | "not_completed") => return body,
                Some("queued" | "running") => continue,
                other => panic!(
                    "getReview returned a status the contract does not list: {other:?} in {body}"
                ),
            }
        }
        panic!("review {id} did not finish within three minutes");
    }

    /// Register the snapshot a draft names, uploading its files first.
    pub async fn upload_snapshot_of(&mut self, draft: &ChangeDraft) {
        let Some(files) = draft.snapshot.clone() else {
            return;
        };
        self.upload_snapshot(A, &files).await;
    }

    /// Upload every file and register the manifest; returns the manifest digest.
    pub async fn upload_snapshot(
        &mut self,
        project: usize,
        files: &BTreeMap<String, String>,
    ) -> String {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        for content in files.values() {
            let digest = plumb_testkit::digest(content.as_bytes());
            let answer = self
                .call(
                    "uploadBlob",
                    Method::PUT,
                    &format!("/v1/blobs/{digest}"),
                    key.clone(),
                    Body::Raw(content.as_bytes().to_vec(), "application/octet-stream"),
                )
                .await;
            answer.expect(&[201, 200]);
        }
        let (manifest, digest) = crate::change::manifest(files);
        let answer = self
            .call(
                "putSnapshot",
                Method::PUT,
                &format!("/v1/snapshots/{digest}"),
                key,
                Body::Raw(manifest, "application/json"),
            )
            .await;
        answer.expect(&[201, 200]);
        digest
    }

    /// Submit an audit; returns its id.
    pub async fn submit_audit(&mut self, project: usize, body: Value) -> String {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        let path = format!("/v1/projects/{}/audits", PROJECTS[project]);
        let answer = self
            .call("submitAudit", Method::POST, &path, key, Body::Json(body))
            .await;
        answer.expect(&[202])["id"]
            .as_str()
            .unwrap_or_else(|| panic!("submitAudit returned no id: {}", answer.body))
            .to_string()
    }

    /// Fetch an audit, waiting until it is completed or not completed.
    pub async fn wait_audit(&mut self, project: usize, id: &str) -> Value {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        for _ in 0..6 {
            let answer = self
                .call(
                    "getAudit",
                    Method::GET,
                    &format!("/v1/audits/{id}?wait=30"),
                    key.clone(),
                    Body::None,
                )
                .await;
            let body = answer.expect(&[200]).clone();
            match body["status"].as_str() {
                Some("completed" | "not_completed") => return body,
                Some("queued" | "running") => continue,
                other => panic!(
                    "getAudit returned a status the contract does not list: {other:?} in {body}"
                ),
            }
        }
        panic!("audit {id} did not finish within three minutes");
    }

    /// Fetch the state of a change.
    pub async fn change_state(&mut self, project: usize, change: &str) -> Value {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        let path = format!("/v1/projects/{}/changes/{change}", PROJECTS[project]);
        self.call("getChange", Method::GET, &path, key, Body::None)
            .await
            .expect(&[200])
            .clone()
    }

    /// Send feedback events for `project`.
    pub async fn feedback(&mut self, project: usize, events: Vec<Value>) -> Answer {
        let key = Some(self.plumb().await.projects[project].integration.clone());
        let path = format!("/v1/projects/{}/feedback", PROJECTS[project]);
        self.call(
            "postFeedback",
            Method::POST,
            &path,
            key,
            Body::Json(json!({"events": events})),
        )
        .await
    }

    /// List rules (maintainer).
    pub async fn rules(&mut self, project: usize, status: Option<&str>) -> Vec<Value> {
        let key = Some(self.plumb().await.projects[project].maintainer.clone());
        let mut path = format!("/v1/projects/{}/rules", PROJECTS[project]);
        if let Some(status) = status {
            path.push_str(&format!("?status={status}"));
        }
        let answer = self
            .call("listRules", Method::GET, &path, key, Body::None)
            .await;
        answer.expect(&[200])["rules"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The learned rules of a project.
    pub async fn learned_rules(&mut self, project: usize) -> Vec<Value> {
        self.rules(project, None)
            .await
            .into_iter()
            .filter(|r| r["origin"] == "learned")
            .collect()
    }

    /// Poll `probe` until it returns Some, or fail naming `what`.
    pub async fn eventually<T>(
        &mut self,
        seconds: u64,
        what: &str,
        mut probe: impl AsyncFnMut(&mut PlumbWorld) -> Option<T>,
    ) -> T {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
        loop {
            if let Some(value) = probe(self).await {
                return value;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "within {seconds}s, {what} never happened"
            );
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    pub fn result(&self) -> &Value {
        self.result
            .as_ref()
            .expect("no review result in this scenario yet")
    }

    pub fn note(&mut self, key: &str, value: Value) {
        self.notes.insert(key.to_string(), value);
    }

    pub fn noted(&self, key: &str) -> Value {
        self.notes
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("nothing noted as {key}"))
    }

    pub async fn teardown(&mut self) {
        if let Some(mut env) = self.env.take() {
            if let Some(gate) = self.held.take() {
                let _ = gate.send(true);
            }
            if let Some(process) = env.process.as_mut() {
                process.stop().await;
            }
            env.stores.remove().await;
        }
    }
}

impl Env {
    async fn start(level: Level, plan: &DeploymentPlan) -> Result<Self, String> {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("scenario-{}", plumb_testkit::short_id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stores = Stores::provision().await?;
        let pki = Pki::issue(&dir)?;
        let sluice = FakeSluice::start(&pki).await?;
        let canary = Canary::start().await?;
        let projects: Vec<ProjectKeys> =
            PROJECTS.iter().map(|p| ProjectKeys::new(ORG, p)).collect();
        let deployment = Deployment {
            projects: projects.clone(),
            profiles: plan.profiles.clone(),
            teams: plan.teams.clone(),
            prices: plan.prices.clone(),
            sweep_every_seconds: 1,
        };
        let toml = deployment.to_toml(&stores, &pki, &sluice.url());
        let script = model_script::install(&sluice);
        let (process, ports, base) = match level {
            Level::Contract => {
                let config =
                    plumb::config::DeploymentConfig::from_toml(&toml).map_err(|e| e.to_string())?;
                let daemon = plumb::daemon::Daemon::assemble(config)
                    .await
                    .map_err(|e| e.to_string())?;
                let ports = daemon.ports();
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| e.to_string())?;
                let base = format!(
                    "http://{}",
                    listener.local_addr().map_err(|e| e.to_string())?
                );
                tokio::spawn(daemon.serve(listener));
                (None, Some(ports), base)
            }
            _ => {
                let binary = PathBuf::from(env!("CARGO_BIN_EXE_plumbd"));
                let process = DaemonProcess::start(&binary, &toml, &dir).await?;
                let base = process.base_url.clone();
                (Some(process), None, base)
            }
        };
        Ok(Self {
            dir,
            stores,
            sluice,
            canary,
            client: PlumbClient::new(base),
            projects,
            script,
            ports,
            process,
            _pki: pki,
        })
    }

    pub fn ports(&self) -> plumb::daemon::Ports {
        self.ports
            .clone()
            .expect("ports exist only at contract level")
    }
}
