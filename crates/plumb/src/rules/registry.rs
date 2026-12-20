//! The Rule registry: the layer resolver, the rule lifecycle and their repository, the only code
//! that touches the rules schema.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use super::domain::layers::{Convention, EffectiveRules, PathScope, RuleDefinition, core_rules};
use super::domain::learned::{ALWAYS_PROTECTED, LearnedEffect, LearnedRule, RuleStatus};
use super::domain::parameters::{Parameters, defaults, merge, set_paths};
use super::{Configuration, Evidence, LearnedRuleCandidate, RuleEffect, RuleSwitch, RulesPort};
use crate::port::PortError;
use crate::project::{ProjectRef, RuleId};
use crate::shared::store::{Store, failed};
use crate::shared::text::digest;
use crate::shared::window::days;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS rules.packs (
    organization text NOT NULL,
    pack text NOT NULL,
    version text NOT NULL,
    body jsonb NOT NULL,
    digest text NOT NULL,
    PRIMARY KEY (organization, pack, version)
);
CREATE TABLE IF NOT EXISTS rules.configurations (
    organization text NOT NULL,
    project text NOT NULL,
    version bigint NOT NULL,
    body jsonb NOT NULL,
    active boolean NOT NULL,
    origin text NOT NULL,
    based_on_replay text,
    pinned jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization, project, version)
);
CREATE TABLE IF NOT EXISTS rules.learned (
    id text PRIMARY KEY,
    organization text NOT NULL,
    project text NOT NULL,
    effect text NOT NULL,
    category text NOT NULL,
    paths jsonb NOT NULL,
    claim text NOT NULL,
    description text NOT NULL,
    status text NOT NULL,
    findings jsonb NOT NULL,
    people bigint NOT NULL,
    replay text,
    reason text,
    revisit_at timestamptz,
    status_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now()
);
";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RulePack {
    #[serde(default)]
    #[allow(dead_code)]
    description: Option<String>,
    rules: Vec<RuleDefinition>,
    #[serde(default)]
    conventions: Vec<Convention>,
    #[serde(default)]
    parameters: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ProjectConfig {
    #[serde(default)]
    extends: Vec<String>,
    #[serde(default)]
    conventions: BTreeMap<String, String>,
    #[serde(default)]
    rules: Vec<RuleDefinition>,
    #[serde(default)]
    scopes: Vec<PathScope>,
    #[serde(default)]
    parameters: Value,
    #[serde(default)]
    protected_categories: Option<Vec<String>>,
}

pub struct Registry {
    store: Store,
}

fn timestamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn learned_from_row(row: &tokio_postgres::Row) -> LearnedRule {
    LearnedRule {
        id: row.get("id"),
        effect: if row.get::<_, String>("effect") == "downgrade" {
            LearnedEffect::Downgrade
        } else {
            LearnedEffect::Withhold
        },
        category: row.get("category"),
        paths: serde_json::from_value(row.get("paths")).unwrap_or_default(),
        claim: row.get("claim"),
        description: row.get("description"),
        status: RuleStatus::parse(&row.get::<_, String>("status")).unwrap_or(RuleStatus::Candidate),
        findings: serde_json::from_value(row.get("findings")).unwrap_or_default(),
        people: row.get("people"),
        replay: row.get("replay"),
        status_at: row.get("status_at"),
        revisit_at: row.get("revisit_at"),
    }
}

fn learned_json(rule: &LearnedRule, revisit: Option<DateTime<Utc>>) -> Value {
    let mut v = json!({
        "id": rule.id,
        "origin": "learned",
        "status": rule.status.as_str(),
        "effect": match rule.effect { LearnedEffect::Withhold => "withhold", LearnedEffect::Downgrade => "downgrade" },
        "scope": {"paths": rule.paths},
        "description": rule.description,
        "provenance": {"findings": rule.findings, "people": rule.people, "replay": rule.replay},
    });
    if let Some(at) = revisit {
        v["revisitAt"] = json!(timestamp(at));
    }
    v
}

/// Refuse what plumb would accept and then ignore, in rules wherever they are written.
fn supported<'a>(rules: impl IntoIterator<Item = &'a RuleDefinition>) -> Result<(), PortError> {
    match rules.into_iter().find_map(RuleDefinition::unsupported) {
        Some(what) => Err(violation(what)),
        None => Ok(()),
    }
}

fn violation(message: impl Into<String>) -> PortError {
    PortError::refused("contract_violation", message)
}

impl Registry {
    pub async fn open(url: &str) -> Result<Self, String> {
        let store = Store::open(url, "rules").await?;
        store.migrate(SCHEMA).await?;
        Ok(Self { store })
    }

    async fn pack(
        &self,
        organization: &str,
        qualified: &str,
    ) -> Result<Option<RulePack>, PortError> {
        let Some((pack, version)) = qualified.split_once('@') else {
            return Ok(None);
        };
        let client = self.store.client().await?;
        let row = client
            .query_opt(
                "SELECT body FROM rules.packs WHERE organization = $1 AND pack = $2 AND version = $3",
                &[&organization, &pack, &version],
            )
            .await
            .map_err(failed)?;
        Ok(row.and_then(|r| serde_json::from_value(r.get(0)).ok()))
    }

    async fn configuration_row(
        &self,
        project: &ProjectRef,
        version: Option<i64>,
    ) -> Result<Option<(i64, Value)>, PortError> {
        let client = self.store.client().await?;
        let row = match version {
            Some(v) => client
                .query_opt(
                    "SELECT version, body FROM rules.configurations WHERE organization = $1 AND project = $2 AND version = $3",
                    &[&project.organization, &project.project, &v],
                )
                .await,
            None => client
                .query_opt(
                    "SELECT version, body FROM rules.configurations WHERE organization = $1 AND project = $2 AND active",
                    &[&project.organization, &project.project],
                )
                .await,
        }
        .map_err(failed)?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    async fn learned_rows(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<(LearnedRule, Option<DateTime<Utc>>)>, PortError> {
        let client = self.store.client().await?;
        let rows = client
            .query(
                "SELECT * FROM rules.learned WHERE organization = $1 AND project = $2 ORDER BY created_at, id",
                &[&project.organization, &project.project],
            )
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .map(|r| (learned_from_row(r), r.get("revisit_at")))
            .collect())
    }

    fn configuration(row: &tokio_postgres::Row) -> Configuration {
        Configuration {
            version: row.get("version"),
            active: row.get("active"),
            origin: row.get("origin"),
            based_on_replay: row.get("based_on_replay"),
            pinned: serde_json::from_value(row.get("pinned")).unwrap_or_default(),
            created_at: timestamp(row.get("created_at")),
        }
    }

    async fn resolve(
        &self,
        project: &ProjectRef,
        version: i64,
        body: &Value,
    ) -> Result<EffectiveRules, PortError> {
        let config: ProjectConfig = serde_json::from_value(body.clone())
            .map_err(|e| violation(format!("ProjectConfig: {e}")))?;
        let mut merged = defaults();
        let mut rules = core_rules();
        let mut conventions = Vec::new();
        for qualified in &config.extends {
            let pack = self
                .pack(&project.organization, qualified)
                .await?
                .ok_or_else(|| {
                    PortError::refused(
                        "pack_version_unknown",
                        format!("the rule pack version {qualified} was never published"),
                    )
                })?;
            merge(&mut merged, &pack.parameters);
            for rule in &pack.rules {
                rules.push(rule.applied(qualified));
            }
            for convention in pack.conventions {
                conventions.push((qualified.clone(), convention));
            }
        }
        for rule in &config.rules {
            rules.push(rule.applied("project"));
        }
        merge(&mut merged, &config.parameters);
        let parameters = Parameters::from_merged(&merged).map_err(violation)?;
        let mut protected = config
            .protected_categories
            .clone()
            .unwrap_or_else(|| vec!["security".into(), "dataLoss".into(), "concurrency".into()]);
        for always in ALWAYS_PROTECTED {
            if !protected.iter().any(|p| p == always) {
                protected.push(always.into());
            }
        }
        Ok(EffectiveRules {
            configuration_version: version,
            packs: config.extends.clone(),
            parameters,
            protected,
            rules,
            conventions,
            declared: config.conventions.clone(),
            scopes: config.scopes.clone(),
            learned: Vec::new(),
            shadow: Vec::new(),
        })
    }
}

#[async_trait]
impl RulesPort for Registry {
    async fn register_candidate(
        &self,
        candidate: LearnedRuleCandidate,
    ) -> Result<RuleId, PortError> {
        let claim = candidate.description.clone();
        self.register_learned(candidate, Evidence { claim, people: 0 })
            .await
    }

    async fn register_learned(
        &self,
        candidate: LearnedRuleCandidate,
        evidence: Evidence,
    ) -> Result<RuleId, PortError> {
        let effect = match candidate.effect {
            RuleEffect::Check => {
                return Err(PortError::refused(
                    "learned_rule_adds_check",
                    "a learned rule may only withhold or downgrade findings",
                ));
            }
            RuleEffect::Withhold => "withhold",
            RuleEffect::Downgrade => "downgrade",
        };
        let effective = self.effective(&candidate.project, None, None).await?;
        if effective.is_protected(&candidate.category) {
            return Err(PortError::refused(
                "protected_category",
                format!(
                    "{} is a protected category; no learned rule may touch it",
                    candidate.category
                ),
            ));
        }
        let id = format!(
            "learned-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let findings: Vec<String> = candidate.evidence.iter().map(|f| f.0.clone()).collect();
        let client = self.store.client().await?;
        client
            .execute(
                "INSERT INTO rules.learned (id, organization, project, effect, category, paths, claim, description, status, findings, people)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'candidate', $9, $10)",
                &[
                    &id,
                    &candidate.project.organization,
                    &candidate.project.project,
                    &effect,
                    &candidate.category,
                    &json!(candidate.paths),
                    &evidence.claim,
                    &candidate.description,
                    &json!(findings),
                    &evidence.people,
                ],
            )
            .await
            .map_err(failed)?;
        Ok(RuleId(id))
    }

    async fn put_pack(
        &self,
        organization: &str,
        pack: &str,
        version: &str,
        body: &Value,
    ) -> Result<bool, PortError> {
        let parsed: RulePack = serde_json::from_value(body.clone())
            .map_err(|e| violation(format!("RulePack: {e}")))?;
        let mut merged = defaults();
        merge(&mut merged, &parsed.parameters);
        let parameters = Parameters::from_merged(&merged).map_err(violation)?;
        if let Some(what) = parameters.unsupported() {
            return Err(violation(what));
        }
        supported(&parsed.rules)?;
        for convention in &parsed.conventions {
            supported(convention.options.iter().flat_map(|o| &o.rules))?;
        }
        let content = digest(body.to_string().as_bytes());
        let client = self.store.client().await?;
        let existing = client
            .query_opt(
                "SELECT digest FROM rules.packs WHERE organization = $1 AND pack = $2 AND version = $3",
                &[&organization, &pack, &version],
            )
            .await
            .map_err(failed)?;
        if let Some(row) = existing {
            let published: String = row.get(0);
            return if published == content {
                Ok(false)
            } else {
                Err(PortError::refused(
                    "pack_version_conflict",
                    format!("{pack}@{version} is already published with other content"),
                ))
            };
        }
        client
            .execute(
                "INSERT INTO rules.packs (organization, pack, version, body, digest) VALUES ($1, $2, $3, $4, $5)",
                &[&organization, &pack, &version, body, &content],
            )
            .await
            .map_err(failed)?;
        Ok(true)
    }

    async fn register_configuration(
        &self,
        project: &ProjectRef,
        body: &Value,
    ) -> Result<Configuration, PortError> {
        // Resolving it checks the contract and that every extended pack version exists.
        let effective = self.resolve(project, 0, body).await?;
        if let Some(what) = effective.parameters.unsupported() {
            return Err(violation(what));
        }
        if effective.parameters.verifier_of_the_same_family() {
            return Err(violation(
                "parameters: models.verify is of the same provider family as models.propose, and the configuration names another; \
                 choose one of another family, or set review.verifierDifferentFamily to false",
            ));
        }
        if effective.scopes.iter().any(|s| s.parameters.is_some()) {
            return Err(violation(
                "scopes: plumb does not support parameters for a path scope yet; set them for the project",
            ));
        }
        let config: ProjectConfig = serde_json::from_value(body.clone())
            .map_err(|e| violation(format!("ProjectConfig: {e}")))?;
        supported(&config.rules)?;
        let mut pinned = Vec::new();
        set_paths(&body["parameters"], "", &mut pinned);
        let mut client = self.store.client().await?;
        let tx = client.transaction().await.map_err(failed)?;
        let next: i64 = tx
            .query_one(
                "SELECT COALESCE(max(version), 0) + 1 FROM rules.configurations WHERE organization = $1 AND project = $2",
                &[&project.organization, &project.project],
            )
            .await
            .map_err(failed)?
            .get(0);
        tx.execute(
            "UPDATE rules.configurations SET active = false WHERE organization = $1 AND project = $2",
            &[&project.organization, &project.project],
        )
        .await
        .map_err(failed)?;
        let row = tx
            .query_one(
                "INSERT INTO rules.configurations (organization, project, version, body, active, origin, pinned)
                 VALUES ($1, $2, $3, $4, true, 'maintainer', $5) RETURNING *",
                &[&project.organization, &project.project, &next, body, &json!(pinned)],
            )
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(Self::configuration(&row))
    }

    async fn configurations(&self, project: &ProjectRef) -> Result<Vec<Configuration>, PortError> {
        let client = self.store.client().await?;
        let rows = client
            .query(
                "SELECT * FROM rules.configurations WHERE organization = $1 AND project = $2 ORDER BY version DESC",
                &[&project.organization, &project.project],
            )
            .await
            .map_err(failed)?;
        Ok(rows.iter().map(Self::configuration).collect())
    }

    async fn activate(
        &self,
        project: &ProjectRef,
        version: i64,
    ) -> Result<Configuration, PortError> {
        let mut client = self.store.client().await?;
        let tx = client.transaction().await.map_err(failed)?;
        let exists = tx
            .query_opt(
                "SELECT 1 FROM rules.configurations WHERE organization = $1 AND project = $2 AND version = $3",
                &[&project.organization, &project.project, &version],
            )
            .await
            .map_err(failed)?;
        if exists.is_none() {
            return Err(PortError::NotFound);
        }
        tx.execute(
            "UPDATE rules.configurations SET active = (version = $3) WHERE organization = $1 AND project = $2",
            &[&project.organization, &project.project, &version],
        )
        .await
        .map_err(failed)?;
        let row = tx
            .query_one(
                "SELECT * FROM rules.configurations WHERE organization = $1 AND project = $2 AND version = $3",
                &[&project.organization, &project.project, &version],
            )
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(Self::configuration(&row))
    }

    async fn effective(
        &self,
        project: &ProjectRef,
        version: Option<i64>,
        candidate: Option<&RuleId>,
    ) -> Result<EffectiveRules, PortError> {
        let mut effective = match self.configuration_row(project, version).await? {
            Some((v, body)) => self.resolve(project, v, &body).await?,
            None if version.is_none() => self.resolve(project, 0, &json!({})).await?,
            None => return Err(PortError::NotFound),
        };
        for (rule, _) in self.learned_rows(project).await? {
            let wanted = candidate.is_some_and(|c| c.0 == rule.id);
            // A learned rule never applies to a protected category, whatever its state.
            if effective.is_protected(&rule.category) {
                continue;
            }
            if rule.status == RuleStatus::Active || wanted {
                effective.learned.push(rule);
            } else if rule.status == RuleStatus::Shadow {
                effective.shadow.push(rule);
            }
        }
        Ok(effective)
    }

    async fn list_rules(
        &self,
        project: &ProjectRef,
        status: Option<RuleStatus>,
    ) -> Result<Vec<Value>, PortError> {
        let effective = self.effective(project, None, None).await?;
        let mut out = Vec::new();
        for rule in &effective.rules {
            let origin = if rule.id.starts_with("core.") {
                "builtin"
            } else if rule.id.starts_with("project.") {
                "project"
            } else {
                "pack"
            };
            out.push(json!({
                "id": rule.id, "origin": origin, "status": "active", "effect": "check",
                "description": rule.intent, "provenance": {},
            }));
        }
        for (qualifier, convention) in &effective.conventions {
            let mut options: Vec<String> = effective
                .declared
                .get(&convention.id)
                .cloned()
                .into_iter()
                .collect();
            for scope in &effective.scopes {
                if let Some(o) = scope.conventions.get(&convention.id) {
                    options.push(o.clone());
                }
            }
            for option in convention
                .options
                .iter()
                .filter(|o| options.contains(&o.id))
            {
                for rule in &option.rules {
                    out.push(json!({
                        "id": format!("{qualifier}.{}", rule.id), "origin": "pack", "status": "active", "effect": "check",
                        "description": rule.intent, "provenance": {},
                    }));
                }
            }
        }
        if status.is_some_and(|s| s != RuleStatus::Active) {
            out.clear();
        }
        for (rule, revisit) in self.learned_rows(project).await? {
            if status.is_none_or(|s| s == rule.status) {
                out.push(learned_json(&rule, revisit));
            }
        }
        Ok(out)
    }

    async fn decide(
        &self,
        project: &ProjectRef,
        rule: &RuleId,
        accept: bool,
        reason: Option<String>,
    ) -> Result<Value, PortError> {
        let found = self
            .learned_rows(project)
            .await?
            .into_iter()
            .find(|(r, _)| r.id == rule.0);
        let Some((learned, _)) = found else {
            let listed = self.list_rules(project, None).await?;
            return if listed.iter().any(|r| r["id"] == rule.0) {
                Err(PortError::refused(
                    "rule_not_awaiting_decision",
                    format!("{} is not waiting for a decision", rule.0),
                ))
            } else {
                Err(PortError::NotFound)
            };
        };
        if learned.status != RuleStatus::AwaitingDecision {
            return Err(PortError::refused(
                "rule_not_awaiting_decision",
                format!(
                    "{} is {}, not waiting for a decision",
                    rule.0,
                    learned.status.as_str()
                ),
            ));
        }
        let status = if accept {
            RuleStatus::Active
        } else {
            RuleStatus::Rejected
        };
        self.switch_rule(
            project,
            rule,
            RuleSwitch {
                status: Some(status),
                reason,
                ..RuleSwitch::default()
            },
        )
        .await?;
        let (updated, revisit) = self
            .learned_rows(project)
            .await?
            .into_iter()
            .find(|(r, _)| r.id == rule.0)
            .ok_or(PortError::NotFound)?;
        Ok(learned_json(&updated, revisit))
    }

    async fn learned(&self, project: &ProjectRef) -> Result<Vec<LearnedRule>, PortError> {
        Ok(self
            .learned_rows(project)
            .await?
            .into_iter()
            .map(|(r, _)| r)
            .collect())
    }

    async fn switch_rule(
        &self,
        project: &ProjectRef,
        rule: &RuleId,
        switch: RuleSwitch,
    ) -> Result<(), PortError> {
        let revisit_days = self
            .effective(project, None, None)
            .await?
            .parameters
            .learning
            .revisit_after_days;
        let revisit =
            (switch.status == Some(RuleStatus::Active)).then(|| Utc::now() + days(revisit_days));
        let client = self.store.client().await?;
        let updated = client
            .execute(
                "UPDATE rules.learned SET
                    status = COALESCE($4, status),
                    replay = COALESCE($5, replay),
                    paths = COALESCE($6, paths),
                    reason = COALESCE($7, reason),
                    revisit_at = CASE WHEN $4 IS NULL THEN revisit_at ELSE $8 END,
                    status_at = CASE WHEN $4 IS NULL THEN status_at ELSE now() END
                 WHERE organization = $1 AND project = $2 AND id = $3",
                &[
                    &project.organization,
                    &project.project,
                    &rule.0,
                    &switch.status.map(|s| s.as_str()),
                    &switch.replay,
                    &switch.paths.map(|p| json!(p)),
                    &switch.reason,
                    &revisit,
                ],
            )
            .await
            .map_err(failed)?;
        if updated == 0 {
            return Err(PortError::NotFound);
        }
        Ok(())
    }
}
