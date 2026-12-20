//! One plumb for one test: the built daemon with its own stores, projects and fake trusted edge.
//! Unlike the acceptance suite's world it can stop the daemon and start it again on the same
//! stores, and it lets a test change the deployment before the first start.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use plumb_testkit::canary::Canary;
use plumb_testkit::client::{Answer, Body, PlumbClient};
use plumb_testkit::deployment::{Deployment, Profile, ProjectKeys};
use plumb_testkit::pki::Pki;
use plumb_testkit::process::DaemonProcess;
use plumb_testkit::sluice::{FakeSluice, Recorded, Reply, When};
use plumb_testkit::stores::Stores;
use reqwest::Method;
use serde_json::{Value, json};

use crate::change::ChangeDraft;

pub const ORG: &str = "org-1";
pub const PROJECT: &str = "proj-a";

const MODELS: [(&str, &str); 6] = [
    ("triage", "family-a"),
    ("context", "family-a"),
    ("propose", "family-a"),
    ("verify", "family-b"),
    ("classify", "family-a"),
    ("critic", "family-b"),
];

/// A configuration with a model for every step and nothing left to chance.
pub fn config() -> Value {
    let models: serde_json::Map<String, Value> = MODELS
        .iter()
        .map(|(step, provider)| {
            let choice = json!({"provider": provider, "model": format!("{step}-model"), "profile": "trusted"});
            (step.to_string(), choice)
        })
        .collect();
    json!({"parameters": {
        "models": models,
        "escalation": {"explorationRate": 0.0, "triageVotes": 0},
    }})
}

pub struct Plumb {
    pub stores: Stores,
    pub sluice: FakeSluice,
    pub canary: Canary,
    pub client: PlumbClient,
    pub keys: ProjectKeys,
    toml: String,
    dir: PathBuf,
    process: DaemonProcess,
}

impl Plumb {
    pub async fn start() -> Self {
        Self::deploy(|_| {}, |toml| toml).await
    }

    /// Start with the deployment and its TOML changed first.
    pub async fn deploy(
        plan: impl FnOnce(&mut Deployment),
        adjust: impl FnOnce(String) -> String,
    ) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("service-{}", plumb_testkit::short_id()));
        std::fs::create_dir_all(&dir).expect("directory");
        let stores = Stores::provision().await.expect("stores");
        let pki = Pki::issue(&dir).expect("certificates");
        let sluice = FakeSluice::start(&pki).await.expect("fake sluice");
        let canary = Canary::start().await.expect("canary");
        let keys = ProjectKeys::new(ORG, PROJECT);
        let mut deployment = Deployment {
            projects: vec![keys.clone()],
            profiles: vec![Profile {
                name: "trusted".into(),
                format: "messages".into(),
            }],
            teams: vec![(ORG.into(), PROJECT.into(), "trusted".into(), "team".into())],
            prices: MODELS
                .iter()
                .map(|(step, _)| (format!("{step}-model"), (1.0, 1.0)))
                .collect(),
            sweep_every_seconds: 1,
        };
        plan(&mut deployment);
        let toml = adjust(deployment.to_toml(&stores, &pki, &sluice.url()));
        let process = Self::daemon(&toml, &dir).await;
        Self {
            client: PlumbClient::new(process.base_url.clone()),
            stores,
            sluice,
            canary,
            keys,
            toml,
            dir,
            process,
        }
    }

    async fn daemon(toml: &str, dir: &std::path::Path) -> DaemonProcess {
        let binary = PathBuf::from(env!("CARGO_BIN_EXE_plumbd"));
        DaemonProcess::start(&binary, toml, dir)
            .await
            .expect("plumbd")
    }

    /// Stop the daemon, whatever it is doing, and start it again on the same stores.
    pub async fn restart(&mut self) {
        self.process.stop().await;
        self.process = Self::daemon(&self.toml, &self.dir).await;
        self.client = PlumbClient::new(self.process.base_url.clone());
    }

    /// Stop everything and drop the database.
    pub async fn finish(mut self) {
        self.process.stop().await;
        self.stores.remove().await;
    }

    pub async fn call(&self, method: Method, path: &str, key: &str, body: Body) -> Answer {
        let operation = format!("{method} {path}");
        self.client
            .call(&operation, method, path, Some(key), body)
            .await
    }

    fn project(&self, path: &str) -> String {
        format!("/v1/projects/{PROJECT}/{path}")
    }

    pub async fn put_config(&self, config: Value) -> Answer {
        let path = self.project("config");
        self.call(
            Method::PUT,
            &path,
            &self.keys.maintainer,
            Body::Json(config),
        )
        .await
    }

    pub async fn configure(&self, config: Value) {
        self.put_config(config).await.expect(&[200]);
    }

    /// Submit a change, its snapshot first; the review's id.
    pub async fn submit(&self, change: &ChangeDraft) -> String {
        if let Some(files) = &change.snapshot {
            self.upload_snapshot(files).await;
        }
        self.submit_request(change.request()).await
    }

    pub async fn submit_request(&self, request: Value) -> String {
        let path = self.project("reviews");
        let answer = self
            .call(
                Method::POST,
                &path,
                &self.keys.integration,
                Body::Json(request),
            )
            .await;
        answer.expect(&[202, 200])["id"]
            .as_str()
            .expect("id")
            .to_string()
    }

    /// Submit an audit; its id.
    pub async fn submit_audit(&self, request: Value) -> String {
        let path = self.project("audits");
        let answer = self
            .call(
                Method::POST,
                &path,
                &self.keys.integration,
                Body::Json(request),
            )
            .await;
        answer.expect(&[202])["id"]
            .as_str()
            .expect("id")
            .to_string()
    }

    /// One text a context's own store answers, for what no operation shows.
    pub async fn query(&self, owner: &str, sql: &str) -> String {
        let client = self.stores.connect_as(owner).await.expect("store");
        client.query_one(sql, &[]).await.expect("query").get(0)
    }

    pub async fn upload_snapshot(&self, files: &BTreeMap<String, String>) -> String {
        for content in files.values() {
            let digest = plumb_testkit::digest(content.as_bytes());
            let body = Body::Raw(content.clone().into_bytes(), "application/octet-stream");
            self.call(
                Method::PUT,
                &format!("/v1/blobs/{digest}"),
                &self.keys.integration,
                body,
            )
            .await
            .expect(&[200, 201]);
        }
        let (manifest, digest) = crate::change::manifest(files);
        self.call(
            Method::PUT,
            &format!("/v1/snapshots/{digest}"),
            &self.keys.integration,
            Body::Raw(manifest, "application/json"),
        )
        .await
        .expect(&[200, 201]);
        digest
    }

    /// A review or an audit as it is now, waiting up to `wait` seconds for it to finish.
    pub async fn job(&self, kind: &str, id: &str, wait: u64) -> Value {
        let path = format!("/v1/{kind}/{id}?wait={wait}");
        self.call(Method::GET, &path, &self.keys.integration, Body::None)
            .await
            .expect(&[200])
            .clone()
    }

    /// Review a change to the end.
    pub async fn review(&self, change: &ChangeDraft) -> Value {
        let id = self.submit(change).await;
        self.job("reviews", &id, 60).await
    }

    pub async fn feedback(&self, events: Value) -> Answer {
        let path = self.project("feedback");
        self.call(
            Method::POST,
            &path,
            &self.keys.integration,
            Body::Json(json!({"events": events})),
        )
        .await
    }

    pub async fn change_state(&self, change: &str) -> Value {
        let path = self.project(&format!("changes/{change}"));
        self.call(Method::GET, &path, &self.keys.integration, Body::None)
            .await
            .expect(&[200])
            .clone()
    }

    /// The status of the one finding returned for a change.
    pub async fn finding_status(&self, change: &str) -> String {
        let state = self.change_state(change).await;
        assert_eq!(
            state["findings"].as_array().map(Vec::len),
            Some(1),
            "{state}"
        );
        state["findings"][0]["status"]
            .as_str()
            .expect("status")
            .to_string()
    }

    pub async fn learned_rules(&self) -> Vec<Value> {
        let path = self.project("rules");
        let answer = self
            .call(Method::GET, &path, &self.keys.maintainer, Body::None)
            .await;
        answer.expect(&[200])["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["origin"] == "learned")
            .cloned()
            .collect()
    }

    /// The proposer reports `candidate` whenever it reads code that holds `marker`.
    pub fn plant(&self, marker: &'static str, candidate: Value) {
        self.sluice.on_fn(When::step("plumb_propose"), move |r| {
            Reply::Tool(if reads_code(r, marker) {
                json!({"candidates": [candidate.clone()]})
            } else {
                json!({"candidates": []})
            })
        });
    }
}

/// Whether the request shows `marker` on a line the change does not remove.
fn reads_code(request: &Recorded, marker: &str) -> bool {
    request.body["messages"][0]["content"]
        .as_str()
        .unwrap_or("")
        .lines()
        .any(|line| line.contains(marker) && !line.starts_with('-'))
}

/// Poll until `probe` holds, or fail naming `what`.
pub async fn eventually(seconds: u64, what: &str, mut probe: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    while !probe().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "within {seconds}s, {what} never happened"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
